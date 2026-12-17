// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Android UI shell. It never loads the engine itself: it starts BounceService (Kotlin FGS, owns
// libbounce_core_ffi.so over JNI) and asks it for status over a MethodChannel (SPEC.md:53).

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

const _service = MethodChannel('com.mdmachine.bounce/service');

/// Starts the service and waits up to ~3 s for its engine probe.
Future<String> startServiceAndProbe() async {
  await _service.invokeMethod<void>('start');
  for (var i = 0; i < 30; i++) {
    final info = await _service.invokeMethod<String>('engineInfo');
    if (info != null) return info;
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }
  return 'service did not report';
}

class AndroidShellApp extends StatefulWidget {
  const AndroidShellApp({super.key});

  @override
  State<AndroidShellApp> createState() => _AndroidShellAppState();
}

class _AndroidShellAppState extends State<AndroidShellApp> {
  String _status = 'Starting BOUNCE service...';

  @override
  void initState() {
    super.initState();
    startServiceAndProbe().then(
      (s) => setState(() => _status = 'Engine: $s'),
      onError: (Object e) => setState(() => _status = 'Service error: $e'),
    );
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'BOUNCE',
      theme: ThemeData(colorSchemeSeed: Colors.deepOrange, brightness: Brightness.dark, useMaterial3: true),
      home: Scaffold(
        appBar: AppBar(title: const Text('BOUNCE')),
        body: Center(child: Text(_status, key: const Key('engine-status'))),
      ),
    );
  }
}
