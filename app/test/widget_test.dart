// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Slice 2d widget tests. They drive the REAL engine (bounce_core_ffi.dll via dart:ffi): real WAV
// fixtures, real conversions, results checked on screen, in the engine and on disk.
// Needs BOUNCE_FFI_DIR = folder with bounce_core_ffi.dll and its codec DLLs (the cargo target dir).

import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:bounce/controller.dart';
import 'package:bounce/engine.dart';
import 'package:bounce/home.dart' show brandUrl, openUrl;
import 'package:bounce/main.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

late Directory dir;
late Engine engine;
late QueueController c;
int _n = 0;

/// 16-bit stereo sine WAV.
String wav(String name, {double secs = 1.0, int sr = 44100, double freq = 440}) {
  final n = (secs * sr).round();
  final b = ByteData(44 + n * 4);
  void s4(int o, String t) => t.codeUnits.asMap().forEach((i, c) => b.setUint8(o + i, c));
  s4(0, 'RIFF');
  b.setUint32(4, 36 + n * 4, Endian.little);
  s4(8, 'WAVEfmt ');
  b.setUint32(16, 16, Endian.little);
  b.setUint16(20, 1, Endian.little);
  b.setUint16(22, 2, Endian.little);
  b.setUint32(24, sr, Endian.little);
  b.setUint32(28, sr * 4, Endian.little);
  b.setUint16(32, 4, Endian.little);
  b.setUint16(34, 16, Endian.little);
  s4(36, 'data');
  b.setUint32(40, n * 4, Endian.little);
  for (var i = 0; i < n; i++) {
    final v = (math.sin(2 * math.pi * freq * i / sr) * 12000).round();
    b.setInt16(44 + i * 4, v, Endian.little);
    b.setInt16(46 + i * 4, -v, Endian.little);
  }
  final p = '${dir.path}\\$name';
  File(p).writeAsBytesSync(b.buffer.asUint8List());
  return p;
}

String out(String p, String ext) => '${p.substring(0, p.lastIndexOf('.'))}.$ext';

Future<void> settle(WidgetTester t, bool Function() done, {Duration timeout = const Duration(seconds: 60)}) async {
  final sw = Stopwatch()..start();
  while (true) {
    await t.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 40)));
    c.poll(force: true);
    await t.pump();
    if (done()) return;
    if (sw.elapsed > timeout) fail('timed out; queue: ${c.items.map((i) => '${i.name}=${i.state}').join(', ')}');
  }
}

Future<void> pumpApp(WidgetTester t, {Future<List<String>> Function()? pick}) async {
  // The runner's minimum window size; the test font (Ahem) is wider than Segoe UI, so this is strict.
  t.view.physicalSize = const Size(1100, 720);
  t.view.devicePixelRatio = 1.0;
  addTearDown(t.view.reset);
  await t.pumpWidget(BounceApp(controller: c, pick: pick ?? () async => <String>[]));
}

/// Delivers a drop exactly as the Windows runner does (MethodChannel 'bounce/drop').
Future<void> drop(WidgetTester t, List<String> paths) async {
  await t.binding.defaultBinaryMessenger.handlePlatformMessage(
    'bounce/drop',
    const StandardMethodCodec().encodeMethodCall(MethodCall('drop', paths)),
    (_) {},
  );
  await t.pump();
}

Map<String, dynamic> engineItem(int id) =>
    (engine.call({'op': 'snapshot'})['items'] as List).cast<Map<String, dynamic>>().firstWhere((i) => i['id'] == id);

void main() {
  final ffiDir = Platform.environment['BOUNCE_FFI_DIR'];

  setUp(() {
    if (ffiDir == null) fail('BOUNCE_FFI_DIR is not set (folder with bounce_core_ffi.dll)');
    dir = Directory('C:\\MD_FastScratch\\bounce_build\\testdata\\flutter_${pid}_${_n++}');
    if (dir.existsSync()) dir.deleteSync(recursive: true);
    dir.createSync(recursive: true);
    final r = Engine.open({
      'journal': '${dir.path}\\q.journal',
      'presets': '${dir.path}\\presets.json',
      'shell_menu_file': '${dir.path}\\shell_menu.txt',
      'workers': 1,
    }, lib: loadEngineLibrary(ffiDir));
    engine = r.engine!;
    c = QueueController(engine);
  });

  tearDown(() {
    c.dispose();
    engine.close();
  });

  testWidgets('shows the engine presets and the licence line', (t) async {
    await pumpApp(t);
    expect(find.text('FLAC (lossless, level 8)'), findsOneWidget);
    expect(find.text('MP3 320k CBR'), findsOneWidget);
    expect(find.textContaining('pure LGPL'), findsOneWidget);
    expect(find.text('Drop audio or video files here'), findsOneWidget);
  });

  testWidgets('footer shows "Built by MDMAchine Audio" and opens https://mdmachine.audio', (t) async {
    final opened = <String>[];
    final prev = openUrl;
    openUrl = opened.add;
    addTearDown(() => openUrl = prev);
    await pumpApp(t);
    final link = find.byKey(const Key('brand_link'));
    expect(link, findsOneWidget);
    expect(find.text('Built by MDMAchine Audio - mdmachine.audio'), findsOneWidget);
    expect(brandUrl, 'https://mdmachine.audio');
    await t.tap(link);
    await t.pump();
    // ignore: avoid_print
    print('brand_link opened: $opened');
    expect(opened, ['https://mdmachine.audio']);
  });

  testWidgets('Explorer drag-and-drop queues the files with the selected preset and converts them', (t) async {
    await pumpApp(t);
    final a = wav('drop a é.wav');
    final b = wav('drop b ジ.wav', freq: 1000);
    await t.tap(find.byKey(const Key('preset-mp3-320')));
    await t.pump();
    await drop(t, [a, b]);
    expect(c.items.length, 2, reason: 'drop did not reach the engine');
    await settle(t, () => c.items.every((i) => i.state == 'done'));
    expect(find.text('DONE'), findsNWidgets(2));
    for (final it in c.items) {
      expect(find.descendant(of: find.byKey(Key('row-${it.id}')), matching: find.text('mp3-320')), findsOneWidget);
    }
    for (final p in [a, b]) {
      expect(File(out(p, 'mp3')).existsSync(), isTrue, reason: 'no MP3 for $p');
    }
    // ignore: avoid_print
    print('drop -> ${c.items.map((i) => '${i.name}: ${i.summary}').join(' | ')}');
  });

  testWidgets('Add files uses the picker and the default FLAC preset', (t) async {
    final a = wav('picked.wav');
    await pumpApp(t, pick: () async => [a]);
    await t.tap(find.byKey(const Key('add-files')));
    await t.pump();
    await settle(t, () => c.items.isNotEmpty && c.items.every((i) => i.state == 'done'));
    expect(File(out(a, 'flac')).existsSync(), isTrue);
    expect(c.items.single.summary, contains('1 verified bit-exact'));
  });

  testWidgets('pause, priority and skip buttons drive the engine', (t) async {
    await pumpApp(t);
    await t.tap(find.byKey(const Key('pause')));
    await t.pump();
    expect(engine.call({'op': 'snapshot'})['paused'], isTrue, reason: 'pause button did not pause the engine');
    final files = [wav('p1.wav'), wav('p2.wav'), wav('p3.wav')];
    await drop(t, files);
    final ids = c.items.map((i) => i.id).toList();
    await t.tap(find.byKey(Key('prio-up-${ids[2]}')));
    await t.pump();
    await t.tap(find.byKey(Key('prio-up-${ids[2]}')));
    await t.pump();
    expect(engineItem(ids[2])['priority'], 2, reason: 'priority button did not reach the engine');
    expect(find.text('+2'), findsOneWidget);
    await t.tap(find.byKey(Key('skip-${ids[1]}')));
    await t.pump();
    expect(engineItem(ids[1])['state'], 'skipped', reason: 'skip button did not reach the engine');
    await t.tap(find.byKey(const Key('pause')));
    await settle(t, () => c.items.where((i) => i.id != ids[1]).every((i) => i.state == 'done'));
    expect(File(out(files[0], 'flac')).existsSync() && File(out(files[2], 'flac')).existsSync(), isTrue);
    expect(File(out(files[1], 'flac')).existsSync(), isFalse, reason: 'a skipped file was converted');
    await t.tap(find.byKey(Key('retry-${ids[1]}')));
    await settle(t, () => c.items.every((i) => i.state == 'done'));
    expect(File(out(files[1], 'flac')).existsSync(), isTrue, reason: 'retry did not run the skipped file');
  });

  testWidgets('staged items (Explorer "Open in BOUNCE") wait for Start with the selected preset', (t) async {
    await pumpApp(t);
    final a = wav('staged.wav');
    c.addStaged([a]);
    await t.pump();
    final id = c.items.single.id;
    expect(find.text('STAGED'), findsOneWidget);
    expect(find.text('choose preset'), findsOneWidget);
    await t.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 400)));
    expect(engineItem(id)['state'], 'staged', reason: 'a staged item started on its own');
    await t.tap(find.byKey(const Key('preset-opus-160')));
    await t.pump();
    await t.tap(find.byKey(Key('start-$id')));
    await settle(t, () => c.items.single.state == 'done');
    expect(File(out(a, 'opus')).existsSync(), isTrue);
  });

  testWidgets('preset editor saves a user preset, rejects bad input and publishes the Explorer menu', (t) async {
    await pumpApp(t);
    await t.tap(find.byKey(const Key('new-preset')));
    await t.pumpAndSettle();
    await t.enterText(find.byKey(const Key('pe-name')), 'Podcast 96');
    await t.enterText(find.byKey(const Key('pe-bitrate')), '96');
    await t.enterText(find.byKey(const Key('pe-subfolder')), '..');
    await t.tap(find.byKey(const Key('pe-save')));
    await t.pumpAndSettle();
    expect(find.byKey(const Key('pe-error')), findsOneWidget, reason: 'invalid sub-folder accepted');
    expect(find.textContaining('plain folder name'), findsOneWidget);
    await t.enterText(find.byKey(const Key('pe-subfolder')), 'podcast');
    await t.tap(find.byKey(const Key('pe-save')));
    await t.pumpAndSettle();
    expect(find.text('Podcast 96'), findsOneWidget);
    final p = (engine.call({'op': 'presets'})['presets'] as List).cast<Map<String, dynamic>>().firstWhere((p) => p['id'] == 'user-podcast-96');
    expect(p['outputs'][0], {'format': 'mp3', 'bitrate': 96000, 'subfolder': 'podcast'});
    final menu = File('${dir.path}\\shell_menu.txt').readAsStringSync();
    expect(menu, contains('preset:user-podcast-96\tConvert: Podcast 96\n'));
    // The new preset is selected and actually converts into its sub-folder.
    final a = wav('talk.wav');
    await drop(t, [a]);
    await settle(t, () => c.items.isNotEmpty && c.items.every((i) => i.state == 'done'));
    expect(File('${dir.path}\\podcast\\talk.mp3').existsSync(), isTrue);
  });
}
