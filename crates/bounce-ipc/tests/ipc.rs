// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2a teeth for the batch pipe: exact framing, single ownership, no lost or duplicated batches
//! under rapid fire, and a user-only ACL.

use std::time::{Duration, Instant};

use bounce_ipc::{decode, encode, read_list, send, write_list, Batch, Server, StartError};

fn unicode_batch(n: usize) -> Batch {
    Batch {
        verb: "preset:flac".into(),
        paths: (0..n).map(|i| format!(r"C:\Music\Björk ジョガ ñ €\{i:04} « déjà vu » 🎧.wav")).collect(),
    }
}

fn pipe(tag: &str) -> String {
    format!(r"\\.\pipe\bounce-ipc-test-{tag}-{}", std::process::id())
}

#[test]
fn frames_round_trip_and_reject_damage() {
    for b in [unicode_batch(0), unicode_batch(1), unicode_batch(500), Batch { verb: String::new(), paths: vec![String::new()] }] {
        let f = encode(&b);
        let body = &f[4..];
        assert_eq!(u32::from_le_bytes(f[..4].try_into().unwrap()) as usize, body.len());
        assert_eq!(decode(body).unwrap(), b, "round trip");
        // Every truncation point must be rejected, never mis-decoded.
        let mut rejected = 0;
        for k in 0..body.len() {
            if decode(&body[..k]).is_err() {
                rejected += 1;
            }
        }
        assert_eq!(rejected, body.len(), "a truncated frame decoded");
        let mut junk = body.to_vec();
        junk.push(0);
        assert!(decode(&junk).is_err(), "trailing bytes accepted");
        let mut magic = body.to_vec();
        magic[0] = b'X';
        assert!(decode(&magic).is_err(), "bad magic accepted");
        println!("frame: {} paths, {} bytes, {} truncations all rejected", b.paths.len(), f.len(), rejected);
    }
}

#[test]
fn list_file_round_trip() {
    let dir = bounce_testkit::scratch_dir("ipc_list");
    let b = unicode_batch(300);
    let p = write_list(&dir, &b).unwrap();
    assert_eq!(read_list(&p).unwrap(), b);
    assert!(write_list(&dir, &Batch { verb: "x".into(), paths: vec!["a\nb".into()] }).is_err(), "line break in a path accepted");
}

#[test]
fn single_owner_and_reclaim() {
    let p = pipe("owner");
    let a = Server::start(&p).expect("first owner");
    match Server::start(&p) {
        Err(StartError::AlreadyRunning) => {}
        Err(e) => panic!("second start: unexpected error {e}"),
        Ok(_) => panic!("second start became a second owner"),
    }
    drop(a);
    let c = Server::start(&p).expect("pipe was not released when the owner dropped");
    drop(c);
}

#[test]
fn rapid_fire_no_loss_no_duplicates() {
    let p = pipe("rapid");
    let s = Server::start(&p).unwrap();
    let n = 500;
    let t0 = Instant::now();
    let mut acks = Vec::with_capacity(n);
    for i in 0..n {
        let b = Batch { verb: "v".into(), paths: vec![format!("file{i}")] };
        acks.push(send(&p, &b, Duration::from_secs(5)).unwrap_or_else(|e| panic!("send {i}: {e}")));
    }
    let send_s = t0.elapsed().as_secs_f64();
    let mut got = Vec::new();
    while got.len() < n {
        let r = s.recv_coalesced(Duration::from_secs(5), Duration::ZERO).expect("batch missing");
        got.extend(r.batch.paths);
    }
    assert!(s.recv_coalesced(Duration::from_millis(300), Duration::ZERO).is_none(), "extra (duplicated) batch received");
    let mut ids = acks.clone();
    ids.sort();
    ids.dedup();
    println!("rapid fire: {n} sends in {send_s:.3}s ({:.0} us each), {} unique acks, {} paths received", send_s * 1e6 / n as f64, ids.len(), got.len());
    assert_eq!(ids.len(), n, "duplicate ack ids");
    let want: Vec<String> = (0..n).map(|i| format!("file{i}")).collect();
    assert_eq!(got, want, "lost, duplicated or reordered batches");
}

/// A client that is slow to read its ack must still get it. Without FlushFileBuffers before
/// DisconnectNamedPipe the server throws the unread ack away, and a real sender would then fall back to
/// launching BOUNCE again: a duplicate batch.
#[test]
fn slow_reader_still_gets_ack() {
    use std::io::{Read, Write};
    let p = pipe("slow");
    let s = Server::start(&p).unwrap();
    let mut ok = 0;
    for i in 0..5 {
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&p).unwrap();
        f.write_all(&encode(&Batch { verb: "v".into(), paths: vec![format!("slow{i}")] })).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let mut ack = [0u8; 12];
        match f.read_exact(&mut ack) {
            Ok(()) if &ack[..4] == b"BACK" => ok += 1,
            Ok(()) => println!("ack {i}: garbage {ack:?}"),
            Err(e) => println!("ack {i}: lost ({e})"),
        }
    }
    let mut got = 0;
    while let Some(r) = s.recv_coalesced(Duration::from_millis(300), Duration::ZERO) {
        got += r.batch.paths.len();
    }
    println!("slow readers: {ok}/5 acks, {got}/5 batches received");
    assert_eq!(got, 5);
    assert_eq!(ok, 5, "acks were discarded before the client read them");
}

#[test]
fn owner_drop_never_hangs() {
    // Drop is bounded and releases the name. (The wedge case, a poke landing on another owner's
    // instance, was hit for real in the Slice 2a red run with the first-instance flag sabotaged.)
    let p = pipe("drop");
    let s = Server::start(&p).unwrap();
    let t0 = Instant::now();
    drop(s);
    let dt = t0.elapsed();
    println!("owner drop took {:.1} ms", dt.as_secs_f64() * 1e3);
    assert!(dt < Duration::from_millis(2500), "Drop hung for {dt:?}");
    assert!(Server::start(&p).is_ok(), "pipe not released after drop");
}

#[test]
fn concurrent_senders_all_arrive() {
    let p = pipe("conc");
    let s = Server::start(&p).unwrap();
    let threads: Vec<_> = (0..16)
        .map(|t| {
            let p = p.clone();
            std::thread::spawn(move || {
                for i in 0..20 {
                    let b = Batch { verb: "v".into(), paths: vec![format!("t{t}-{i}")] };
                    send(&p, &b, Duration::from_secs(10)).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let mut got = Vec::new();
    while let Some(r) = s.recv_coalesced(Duration::from_millis(500), Duration::ZERO) {
        got.extend(r.batch.paths);
    }
    got.sort();
    let mut want: Vec<String> = (0..16).flat_map(|t| (0..20).map(move |i| format!("t{t}-{i}"))).collect();
    want.sort();
    println!("16 threads x 20 sends: {} received", got.len());
    assert_eq!(got, want);
}

#[test]
fn coalescing_merges_same_verb_only() {
    let p = pipe("coal");
    let s = Server::start(&p).unwrap();
    for (verb, path) in [("a", "1"), ("a", "2"), ("b", "3"), ("a", "4")] {
        send(&p, &Batch { verb: verb.into(), paths: vec![path.into()] }, Duration::from_secs(5)).unwrap();
    }
    let w = Duration::from_millis(200);
    let r1 = s.recv_coalesced(Duration::from_secs(2), w).unwrap();
    let r2 = s.recv_coalesced(Duration::from_secs(2), w).unwrap();
    let r3 = s.recv_coalesced(Duration::from_secs(2), w).unwrap();
    println!("coalesced: {:?}/{} {:?}/{} {:?}/{}", r1.batch.paths, r1.parts, r2.batch.paths, r2.parts, r3.batch.paths, r3.parts);
    assert_eq!((r1.batch.verb.as_str(), r1.batch.paths.clone(), r1.parts), ("a", vec!["1".to_string(), "2".into()], 2));
    assert_eq!((r2.batch.verb.as_str(), r2.batch.paths.clone()), ("b", vec!["3".to_string()]));
    assert_eq!((r3.batch.verb.as_str(), r3.batch.paths.clone()), ("a", vec!["4".to_string()]));
}

#[test]
fn pipe_acl_is_user_only_with_medium_label() {
    let sid = bounce_ipc::user_sid().expect("user SID");
    let sddl = bounce_ipc::pipe_sddl();
    println!("pipe SDDL: {sddl}");
    assert!(sid.starts_with("S-1-5-"), "unexpected SID {sid}");
    assert_eq!(sddl, format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)S:(ML;;NW;;;ME)"));
}
