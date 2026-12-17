// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'dart:async';
import 'dart:io';
import 'dart:ui';

import 'package:flutter/material.dart';

import 'android_shell.dart';
import 'controller.dart';
import 'engine.dart';
import 'home.dart';
import 'theme.dart';

/// Data locations (BOUNCE_DATA_DIR puts everything in one folder, for tests and portable use).
Map<String, String> dataPaths() {
  final one = Platform.environment['BOUNCE_DATA_DIR'];
  final roaming = one ?? '${Platform.environment['APPDATA']}\\BOUNCE';
  final local = one ?? '${Platform.environment['LOCALAPPDATA']}\\BOUNCE';
  return {
    'presets': '$roaming\\presets.json',
    'shell_menu_file': '$roaming\\shell_menu.txt',
    'journal': '$local\\queue.journal',
  };
}

/// Local diagnostics only (never sent anywhere): startup stages and uncaught errors, appended to
/// bounce.log next to the queue journal.
void blog(String m) {
  try {
    final f = File(dataPaths()['journal']!.replaceFirst('queue.journal', 'bounce.log'));
    f.parent.createSync(recursive: true);
    f.writeAsStringSync('${DateTime.now().toIso8601String()} [$pid] $m\n', mode: FileMode.append, flush: true);
  } catch (_) {}
}

Future<void> main(List<String> args) async {
  await runZonedGuarded(() => _main(args), (e, st) => blog('uncaught: $e\n$st'));
}

Future<void> _main(List<String> args) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (Platform.isAndroid) {
    // Android: the UI only talks to BounceService over a MethodChannel (SPEC.md:53).
    runApp(const AndroidShellApp());
    return;
  }
  FlutterError.onError = (d) {
    blog('flutter error: ${d.exceptionAsString()}\n${d.stack}');
    FlutterError.presentError(d);
  };
  PlatformDispatcher.instance.onError = (e, st) {
    blog('platform error: $e\n$st');
    return true;
  };
  blog('start ${args.join(' ')}');
  final initial = readBatchList(args);
  final OpenResult r;
  try {
    r = Engine.open({...dataPaths(), 'pipe': true, 'initial': ?initial});
  } catch (e, st) {
    blog('engine open failed: $e\n$st');
    runApp(MaterialApp(theme: Studio.theme(), home: Scaffold(body: Center(child: Text('BOUNCE could not start its engine:\n$e')))));
    return;
  }
  // The Explorer list file has been delivered (queued here, or forwarded to the running BOUNCE).
  final li = args.indexOf('--batch-list');
  if (li >= 0 && li + 1 < args.length) {
    try {
      File(args[li + 1]).deleteSync();
    } catch (_) {}
  }
  if (r.forwarded) {
    blog('forwarded to the running BOUNCE; exiting');
    exit(0); // another BOUNCE window owns the queue and now has our files
  }
  blog('engine open (resumed ${r.reply['resumed']})');
  final engine = r.engine!;
  final controller = QueueController(engine)..startPolling();
  blog('controller ready: ${controller.presets.length} presets');
  // Publish the preset list for the Explorer menu.
  try {
    engine.call({'op': 'write_shell_menu'});
  } catch (_) {}
  AppLifecycleListener(onExitRequested: () async {
    controller.dispose();
    engine.close(); // running jobs stay pending in the journal and resume next launch
    return AppExitResponse.exit;
  });
  runApp(BounceApp(controller: controller));
  WidgetsBinding.instance.addPostFrameCallback((_) => blog('first frame'));
}

class BounceApp extends StatelessWidget {
  const BounceApp({super.key, required this.controller, this.pick});
  final QueueController controller;
  final Future<List<String>> Function()? pick;

  @override
  Widget build(BuildContext context) => MaterialApp(
        title: 'BOUNCE',
        debugShowCheckedModeBanner: false,
        theme: Studio.theme(),
        home: HomePage(controller: controller, pick: pick ?? pickFiles),
      );
}
