// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// dart:ffi binding to bounce_core_ffi.dll (Rust): four C functions, JSON in and out.

import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';

typedef _OpenC = Pointer<Void> Function(Pointer<Utf8>, Pointer<Pointer<Utf8>>);
typedef _CallC = Pointer<Utf8> Function(Pointer<Void>, Pointer<Utf8>);
typedef _FreeC = Void Function(Pointer<Utf8>);
typedef _FreeD = void Function(Pointer<Utf8>);
typedef _CloseC = Void Function(Pointer<Void>);
typedef _CloseD = void Function(Pointer<Void>);
typedef _PickC = Pointer<Utf8> Function(Pointer<Utf8>);
typedef _SetDllDirC = Int32 Function(Pointer<Utf16>);
typedef _SetDllDirD = int Function(Pointer<Utf16>);

class EngineError implements Exception {
  EngineError(this.message);
  final String message;
  @override
  String toString() => message;
}

/// Loads the engine library. `dir` = folder with bounce_core_ffi.dll and its codec DLLs
/// (defaults to the app folder; BOUNCE_FFI_DIR overrides it for tests).
DynamicLibrary loadEngineLibrary([String? dir]) {
  dir ??= Platform.environment['BOUNCE_FFI_DIR'] ?? File(Platform.resolvedExecutable).parent.path;
  if (Platform.isWindows) {
    // Let Windows resolve avcodec/avformat/... from the same folder as the engine DLL.
    final k32 = DynamicLibrary.open('kernel32.dll');
    final setDir = k32.lookupFunction<_SetDllDirC, _SetDllDirD>('SetDllDirectoryW');
    final w = dir.toNativeUtf16();
    setDir(w);
    calloc.free(w);
    return DynamicLibrary.open('$dir${Platform.pathSeparator}bounce_core_ffi.dll');
  }
  return DynamicLibrary.open('$dir/libbounce_core_ffi.so');
}

class OpenResult {
  OpenResult(this.engine, this.reply);
  final Engine? engine;
  final Map<String, dynamic> reply;
  bool get forwarded => reply['forwarded'] == true;
}

class Engine {
  Engine._(DynamicLibrary lib, this._h)
      : _call = lib.lookupFunction<_CallC, _CallC>('bounce_call'),
        _free = lib.lookupFunction<_FreeC, _FreeD>('bounce_free'),
        _close = lib.lookupFunction<_CloseC, _CloseD>('bounce_close');

  final Pointer<Void> _h;
  final _CallC _call;
  final _FreeD _free;
  final _CloseD _close;
  bool _closed = false;

  /// Opens the engine. When another BOUNCE already owns the pipe, the initial batch is forwarded
  /// to it and `engine` is null: the caller should exit.
  static OpenResult open(Map<String, dynamic> config, {DynamicLibrary? lib}) {
    lib ??= loadEngineLibrary();
    final open = lib.lookupFunction<_OpenC, _OpenC>('bounce_open');
    final free = lib.lookupFunction<_FreeC, _FreeD>('bounce_free');
    final cfg = jsonEncode(config).toNativeUtf8();
    final reply = calloc<Pointer<Utf8>>();
    try {
      final h = open(cfg, reply);
      final text = reply.value.toDartString();
      free(reply.value);
      final m = jsonDecode(text) as Map<String, dynamic>;
      if (m['ok'] != true) throw EngineError(m['error']?.toString() ?? 'engine failed to open');
      return OpenResult(h == nullptr ? null : Engine._(lib, h), m);
    } finally {
      calloc.free(cfg);
      calloc.free(reply);
    }
  }

  /// One request. Throws EngineError when the engine replies {"ok":false}.
  Map<String, dynamic> call(Map<String, dynamic> req) {
    if (_closed) throw EngineError('engine closed');
    final r = jsonEncode(req).toNativeUtf8();
    try {
      final p = _call(_h, r);
      final text = p.toDartString();
      _free(p);
      final m = jsonDecode(text) as Map<String, dynamic>;
      if (m['ok'] != true) throw EngineError(m['error']?.toString() ?? 'engine error');
      return m;
    } finally {
      calloc.free(r);
    }
  }

  void close() {
    if (!_closed) {
      _closed = true;
      _close(_h);
    }
  }
}

/// Native "Add files" dialog, run in a background isolate so the UI keeps painting.
Future<List<String>> pickFiles({String title = 'Add audio or video files', String? dir}) {
  final d = dir ?? Platform.environment['BOUNCE_FFI_DIR'] ?? File(Platform.resolvedExecutable).parent.path;
  return Isolate.run(() {
    final lib = loadEngineLibrary(d);
    final pick = lib.lookupFunction<_PickC, _PickC>('bounce_pick_files');
    final free = lib.lookupFunction<_FreeC, _FreeD>('bounce_free');
    final t = title.toNativeUtf8();
    try {
      final p = pick(t);
      final m = jsonDecode(p.toDartString()) as Map<String, dynamic>;
      free(p);
      if (m['ok'] != true) throw EngineError(m['error']?.toString() ?? 'dialog failed');
      return (m['paths'] as List).cast<String>();
    } finally {
      calloc.free(t);
    }
  });
}

/// Reads the `--batch-list` file the Explorer menu hands to a cold-started BOUNCE.
Map<String, dynamic>? readBatchList(List<String> args) {
  final i = args.indexOf('--batch-list');
  if (i < 0 || i + 1 >= args.length) return null;
  final f = File(args[i + 1]);
  if (!f.existsSync()) return null;
  final lines = const LineSplitter().convert(f.readAsStringSync());
  if (lines.isEmpty || lines.first != 'BNC-LIST 1' || lines.length < 2 || !lines[1].startsWith('verb\t')) return null;
  return {'verb': lines[1].substring(5), 'paths': lines.skip(2).where((l) => l.isNotEmpty).toList()};
}
