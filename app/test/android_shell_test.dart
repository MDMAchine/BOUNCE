// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'package:bounce/android_shell.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const serviceChannel = MethodChannel(kAndroidServiceChannel);
  const eventsChannel = MethodChannel(kAndroidEventsChannel);

  late List<MethodCall> calls;
  late Map<String, Object?> status;
  late List<Map<String, Object?>> jobs;

  setUp(() {
    calls = <MethodCall>[];
    status = <String, Object?>{
      'text': 'Queue idle',
      'resumable': false,
      'running': false,
      'paused': null,
    };
    jobs = <Map<String, Object?>>[];

    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(serviceChannel, (call) async {
      calls.add(call);
      switch (call.method) {
        case 'start':
          return null;
        case 'engineInfo':
          return 'abi=1 engine=stub';
        case 'enqueue':
          final args = (call.arguments as Map<Object?, Object?>);
          final inputs = (args['inputs'] as List<Object?>).cast<String>();
          final preset = args['preset'] as String;
          for (var i = 0; i < inputs.length; i++) {
            jobs.add({
              'id': jobs.length + 1,
              'batch': 1,
              'input': inputs[i],
              'preset': preset,
              'state': 'QUEUED',
              'error': null,
            });
          }
          status = {
            'text': 'Converting: ${jobs.length} left',
            'resumable': false,
            'running': true,
            'paused': null,
          };
          return null;
        case 'pause':
          status = {
            'text': 'Paused: ${jobs.length} left. Tap to resume',
            'resumable': jobs.isNotEmpty,
            'running': false,
            'paused': 'USER',
          };
          return null;
        case 'resume':
          status = {
            'text': 'Queue idle',
            'resumable': false,
            'running': false,
            'paused': null,
          };
          for (final j in jobs) {
            j['state'] = 'DONE';
          }
          return null;
        case 'snapshot':
          return jobs;
        case 'status':
          return status;
        default:
          return null;
      }
    });

    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(eventsChannel, (call) async => null);
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(serviceChannel, null);
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(eventsChannel, null);
  });

  testWidgets('AndroidShellApp probes engine, enqueues, pauses, and resumes via MethodChannel', (t) async {
    await t.pumpWidget(AndroidShellApp(pickInputs: () async => ['/sdcard/Music/a.wav', '/sdcard/Music/b.wav']));
    await t.pumpAndSettle();

    expect(find.byKey(const Key('engine-status')), findsOneWidget);
    expect(find.text('Engine: abi=1 engine=stub'), findsOneWidget);
    expect(find.text('Queue idle'), findsOneWidget);

    await t.tap(find.byKey(const Key('enqueue-btn')));
    await t.pumpAndSettle();
    expect(find.text('/sdcard/Music/a.wav'), findsOneWidget);
    expect(find.text('/sdcard/Music/b.wav'), findsOneWidget);
    expect(find.text('Converting: 2 left'), findsOneWidget);

    await t.tap(find.byKey(const Key('pause-btn')));
    await t.pumpAndSettle();
    expect(find.byKey(const Key('resume-banner')), findsOneWidget);
    expect(find.text('Paused: 2 left. Tap to resume'), findsOneWidget);

    await t.tap(find.byKey(const Key('resume-banner')));
    await t.pumpAndSettle();
    expect(find.text('DONE'), findsNWidgets(2));
    expect(find.byKey(const Key('resume-banner')), findsNothing);

    final methods = calls.map((c) => c.method).toList();
    expect(methods, containsAllInOrder(['start', 'engineInfo', 'enqueue', 'pause', 'resume']));
  });

  testWidgets('AndroidShellApp updates live from EventChannel progress events', (t) async {
    await t.pumpWidget(const AndroidShellApp());
    await t.pumpAndSettle();

    const codec = StandardMethodCodec();
    await t.binding.defaultBinaryMessenger.handlePlatformMessage(
      kAndroidEventsChannel,
      codec.encodeSuccessEnvelope({
        'status': {
          'text': 'Paused: 1 left. Tap to resume',
          'resumable': true,
          'running': false,
          'paused': 'RESTORED',
        },
        'jobs': [
          {
            'id': 7,
            'batch': 2,
            'input': '/sdcard/Music/restored.wav',
            'preset': 'flac',
            'state': 'QUEUED',
            'error': null,
          },
        ],
      }),
      (_) {},
    );
    await t.pumpAndSettle();

    expect(find.text('Paused: 1 left. Tap to resume'), findsOneWidget);
    expect(find.byKey(const Key('resume-banner')), findsOneWidget);
    expect(find.text('/sdcard/Music/restored.wav'), findsOneWidget);
  });
}
