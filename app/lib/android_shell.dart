// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Android UI shell. It never loads the engine itself: it starts BounceService (Kotlin FGS, owns
// libbounce_core_ffi.so over JNI) and drives it over MethodChannel + EventChannel (SPEC.md:53).

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

const kAndroidServiceChannel = 'com.mdmachine.bounce/service';
const kAndroidEventsChannel = 'com.mdmachine.bounce/events';

const _defaultPresets = <String>['flac', 'mp3-320', 'opus-160', 'analyze'];

class AndroidJob {
  const AndroidJob({
    required this.id,
    required this.batch,
    required this.input,
    required this.preset,
    required this.state,
    this.error,
  });

  final int id;
  final int batch;
  final String input;
  final String preset;
  final String state;
  final String? error;

  factory AndroidJob.fromMap(Map<Object?, Object?> m) => AndroidJob(
        id: (m['id'] as num?)?.toInt() ?? 0,
        batch: (m['batch'] as num?)?.toInt() ?? 0,
        input: m['input']?.toString() ?? '',
        preset: m['preset']?.toString() ?? '',
        state: m['state']?.toString() ?? 'QUEUED',
        error: m['error']?.toString(),
      );
}

class AndroidQueueStatus {
  const AndroidQueueStatus({
    required this.text,
    required this.resumable,
    required this.running,
    this.paused,
  });

  final String text;
  final bool resumable;
  final bool running;
  final String? paused;

  factory AndroidQueueStatus.fromMap(Map<Object?, Object?> m) => AndroidQueueStatus(
        text: m['text']?.toString() ?? 'Queue idle',
        resumable: m['resumable'] == true,
        running: m['running'] == true,
        paused: m['paused']?.toString(),
      );
}

class AndroidQueueEvent {
  const AndroidQueueEvent({required this.status, required this.jobs});

  final AndroidQueueStatus status;
  final List<AndroidJob> jobs;

  factory AndroidQueueEvent.fromMap(Map<Object?, Object?> m) {
    final statusMap = (m['status'] as Map<Object?, Object?>?) ?? const <Object?, Object?>{};
    final rawJobs = (m['jobs'] as List<Object?>?) ?? const <Object?>[];
    return AndroidQueueEvent(
      status: AndroidQueueStatus.fromMap(statusMap),
      jobs: rawJobs.whereType<Map<Object?, Object?>>().map(AndroidJob.fromMap).toList(),
    );
  }
}

/// Typed client for BounceService over MethodChannel + EventChannel.
class AndroidServiceClient {
  const AndroidServiceClient({
    this.service = const MethodChannel(kAndroidServiceChannel),
    this.eventChannel = const EventChannel(kAndroidEventsChannel),
  });

  final MethodChannel service;
  final EventChannel eventChannel;

  Future<void> start() => service.invokeMethod<void>('start');

  Future<String?> engineInfo() => service.invokeMethod<String>('engineInfo');

  Future<void> enqueue(List<String> inputs, String preset) =>
      service.invokeMethod<void>('enqueue', {'inputs': inputs, 'preset': preset});

  Future<void> pause() => service.invokeMethod<void>('pause');

  Future<void> resume() => service.invokeMethod<void>('resume');

  Future<List<AndroidJob>> snapshot() async {
    final raw = await service.invokeMethod<List<Object?>>('snapshot');
    if (raw == null) return const [];
    return raw.whereType<Map<Object?, Object?>>().map(AndroidJob.fromMap).toList();
  }

  Future<AndroidQueueStatus> status() async {
    final raw = await service.invokeMethod<Map<Object?, Object?>>('status');
    return AndroidQueueStatus.fromMap(raw ?? const <Object?, Object?>{});
  }

  Stream<AndroidQueueEvent> events() => eventChannel
      .receiveBroadcastStream()
      .where((e) => e is Map<Object?, Object?>)
      .map((e) => AndroidQueueEvent.fromMap(e as Map<Object?, Object?>));
}

/// Starts the service and waits up to ~3 s for its engine probe.
Future<String> startServiceAndProbe([AndroidServiceClient client = const AndroidServiceClient()]) async {
  await client.start();
  for (var i = 0; i < 30; i++) {
    final info = await client.engineInfo();
    if (info != null) return info;
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }
  return 'service did not report';
}

class AndroidShellApp extends StatefulWidget {
  const AndroidShellApp({
    super.key,
    this.client = const AndroidServiceClient(),
    this.pickInputs,
  });

  final AndroidServiceClient client;
  final Future<List<String>> Function()? pickInputs;

  @override
  State<AndroidShellApp> createState() => _AndroidShellAppState();
}

class _AndroidShellAppState extends State<AndroidShellApp> {
  String _engineStatus = 'Starting BOUNCE service...';
  AndroidQueueStatus _queueStatus = const AndroidQueueStatus(text: 'Queue idle', resumable: false, running: false);
  List<AndroidJob> _jobs = const [];
  String _preset = _defaultPresets.first;
  StreamSubscription<AndroidQueueEvent>? _sub;

  @override
  void initState() {
    super.initState();
    _init();
  }

  Future<void> _init() async {
    _sub = widget.client.events().listen(
      (ev) {
        if (!mounted) return;
        setState(() {
          _queueStatus = ev.status;
          _jobs = ev.jobs;
        });
      },
      onError: (_) {},
    );
    try {
      final info = await startServiceAndProbe(widget.client);
      if (!mounted) return;
      setState(() => _engineStatus = 'Engine: $info');
      await _refresh();
    } catch (e) {
      if (!mounted) return;
      setState(() => _engineStatus = 'Service error: $e');
    }
  }

  Future<void> _refresh() async {
    try {
      final st = await widget.client.status();
      final jobs = await widget.client.snapshot();
      if (!mounted) return;
      setState(() {
        _queueStatus = st;
        _jobs = jobs;
      });
    } catch (_) {}
  }

  Future<void> _enqueue() async {
    final inputs = widget.pickInputs != null ? await widget.pickInputs!() : const <String>[];
    if (inputs.isEmpty) return;
    await widget.client.enqueue(inputs, _preset);
    await _refresh();
  }

  Future<void> _pause() async {
    await widget.client.pause();
    await _refresh();
  }

  Future<void> _resume() async {
    await widget.client.resume();
    await _refresh();
  }

  @override
  void dispose() {
    _sub?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'BOUNCE',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(colorSchemeSeed: Colors.deepOrange, brightness: Brightness.dark, useMaterial3: true),
      home: Scaffold(
        appBar: AppBar(
          title: const Text('BOUNCE'),
          actions: [
            IconButton(
              key: const Key('refresh-btn'),
              icon: const Icon(Icons.refresh),
              tooltip: 'Refresh queue',
              onPressed: _refresh,
            ),
          ],
        ),
        body: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(_engineStatus, key: const Key('engine-status')),
              const SizedBox(height: 8),
              Text(_queueStatus.text, key: const Key('queue-status'), style: Theme.of(context).textTheme.titleMedium),
              if (_queueStatus.resumable) ...[
                const SizedBox(height: 8),
                FilledButton.icon(
                  key: const Key('resume-banner'),
                  onPressed: _resume,
                  icon: const Icon(Icons.play_arrow),
                  label: const Text('Tap to resume queue'),
                ),
              ],
              const SizedBox(height: 12),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  DropdownButton<String>(
                    key: const Key('preset-dropdown'),
                    value: _preset,
                    items: _defaultPresets
                        .map((p) => DropdownMenuItem<String>(value: p, child: Text(p)))
                        .toList(),
                    onChanged: (v) {
                      if (v != null) setState(() => _preset = v);
                    },
                  ),
                  FilledButton(
                    key: const Key('enqueue-btn'),
                    onPressed: _enqueue,
                    child: const Text('Enqueue'),
                  ),
                  OutlinedButton(
                    key: const Key('pause-btn'),
                    onPressed: _pause,
                    child: const Text('Pause'),
                  ),
                  OutlinedButton(
                    key: const Key('resume-btn'),
                    onPressed: _resume,
                    child: const Text('Resume'),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              Expanded(
                child: _jobs.isEmpty
                    ? const Center(child: Text('No queued jobs', key: Key('empty-queue')))
                    : ListView.builder(
                        itemCount: _jobs.length,
                        itemBuilder: (_, i) {
                          final j = _jobs[i];
                          return ListTile(
                            key: Key('android-job-${j.id}'),
                            title: Text(j.input),
                            subtitle: Text(j.error != null ? '${j.preset} - ${j.error}' : j.preset),
                            trailing: Text(j.state),
                          );
                        },
                      ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
