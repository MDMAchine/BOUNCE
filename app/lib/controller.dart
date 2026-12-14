// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'dart:async';

import 'package:flutter/foundation.dart';

import 'engine.dart';

class QueueItem {
  QueueItem.fromJson(Map<String, dynamic> j)
      : id = j['id'] as int,
        input = j['input'] as String,
        preset = j['preset'] as String,
        priority = j['priority'] as int,
        state = j['state'] as String,
        runs = j['runs'] as int,
        doneFrames = j['done_frames'] as int,
        totalFrames = j['total_frames'] as int,
        summary = j['summary'] as String,
        outputs = (j['outputs'] as List).cast<String>(),
        error = j['error'] as String?;

  final int id;
  final String input;
  final String preset;
  final int priority;
  final String state;
  final int runs;
  final int doneFrames;
  final int totalFrames;
  final String summary;
  final List<String> outputs;
  final String? error;

  String get name => input.split(RegExp(r'[\\/]')).last;
  double? get progress => state == 'running' && totalFrames > 0 ? (doneFrames / totalFrames).clamp(0.0, 1.0) : null;
  bool get finished => const {'done', 'skipped', 'failed', 'cancelled'}.contains(state);
}

class PresetInfo {
  PresetInfo.fromJson(this.json)
      : id = json['id'] as String,
        name = json['name'] as String,
        builtin = json['builtin'] == true;
  final Map<String, dynamic> json;
  final String id;
  final String name;
  final bool builtin;
}

/// All UI state comes from the engine; the controller only polls and forwards actions.
class QueueController extends ChangeNotifier {
  QueueController(this.engine, {this.shellMenu = true}) {
    _loadPresets();
    final v = engine.call({'op': 'version'});
    licence = (v['licence_warnings'] as List).isEmpty
        ? 'codecs: FFmpeg ${v['avcodec']} (${v['avcodec_license']}): pure LGPL'
        : 'licence warning: ${(v['licence_warnings'] as List).join('; ')}';
    version = v['bounce'] as String;
    poll(force: true);
  }

  final Engine engine;
  final bool shellMenu;
  List<QueueItem> items = const [];
  List<PresetInfo> presets = const [];
  String selectedPreset = 'flac';
  bool paused = false;
  int resumed = 0;
  String licence = '';
  String version = '';
  String? lastError;
  int _generation = -1;
  Timer? _timer;

  void startPolling([Duration every = const Duration(milliseconds: 150)]) {
    _timer ??= Timer.periodic(every, (_) => poll());
  }

  void _loadPresets() {
    final r = engine.call({'op': 'presets'});
    presets = (r['presets'] as List).map((p) => PresetInfo.fromJson(p as Map<String, dynamic>)).toList();
    if (!presets.any((p) => p.id == selectedPreset) && presets.isNotEmpty) selectedPreset = presets.first.id;
  }

  /// Refreshes from the engine. Cheap when nothing changed (generation check), except while an item
  /// runs (progress moves without a generation bump).
  void poll({bool force = false}) {
    final running = items.any((i) => i.state == 'running');
    if (!force && !running) {
      final g = engine.call({'op': 'generation'})['generation'] as int;
      if (g == _generation) return;
    }
    final s = engine.call({'op': 'snapshot'});
    _generation = s['generation'] as int;
    paused = s['paused'] as bool;
    resumed = s['resumed'] as int;
    items = (s['items'] as List).map((i) => QueueItem.fromJson(i as Map<String, dynamic>)).toList();
    notifyListeners();
  }

  void _act(Map<String, dynamic> req) {
    try {
      engine.call(req);
      lastError = null;
    } on EngineError catch (e) {
      lastError = e.message;
    }
    poll(force: true);
  }

  void selectPreset(String id) {
    selectedPreset = id;
    notifyListeners();
  }

  /// Files dropped on the window or picked in the dialog: queued with the selected preset.
  void addPaths(List<String> paths, {String? preset}) {
    if (paths.isEmpty) return;
    _act({'op': 'add', 'paths': paths, 'preset': preset ?? selectedPreset, 'priority': 0});
  }

  void addStaged(List<String> paths) => _act({'op': 'add', 'paths': paths});
  void skip(int id) => _act({'op': 'skip', 'id': id});
  void retry(int id) => _act({'op': 'retry', 'id': id});
  void start(int id) => _act({'op': 'start', 'id': id, 'preset': selectedPreset});
  void setPriority(int id, int p) => _act({'op': 'set_priority', 'id': id, 'priority': p});
  void clearFinished() => _act({'op': 'clear_finished'});
  void togglePause() => _act({'op': 'pause', 'paused': !paused});

  /// Saves a user preset and republishes the Explorer menu so it lists the preset too.
  String? savePreset(Map<String, dynamic> preset) {
    try {
      engine.call({'op': 'save_preset', 'preset': preset});
      _loadPresets();
      selectedPreset = preset['id'] as String;
      if (shellMenu) engine.call({'op': 'write_shell_menu'});
      notifyListeners();
      return null;
    } on EngineError catch (e) {
      return e.message;
    }
  }

  String? deletePreset(String id) {
    try {
      engine.call({'op': 'delete_preset', 'id': id});
      _loadPresets();
      if (shellMenu) engine.call({'op': 'write_shell_menu'});
      notifyListeners();
      return null;
    } on EngineError catch (e) {
      return e.message;
    }
  }

  int count(String state) => items.where((i) => i.state == state).length;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }
}
