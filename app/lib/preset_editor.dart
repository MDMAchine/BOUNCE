// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'package:flutter/material.dart';

import 'controller.dart';
import 'theme.dart';

const _lossless = {'flac', 'wav', 'aiff', 'alac', 'wavpack', 'ape'};
const _formats = ['flac', 'wav', 'aiff', 'alac', 'wavpack', 'ape', 'mp3', 'aac', 'opus', 'vorbis', 'ac3'];

/// Builds a user preset; the engine validates it (unknown values come back as an error message).
class PresetEditor extends StatefulWidget {
  const PresetEditor({super.key, required this.c});
  final QueueController c;

  @override
  State<PresetEditor> createState() => _PresetEditorState();
}

class _PresetEditorState extends State<PresetEditor> {
  final name = TextEditingController(text: 'My preset');
  final bitrate = TextEditingController(text: '256');
  final subfolder = TextEditingController();
  String format = 'mp3';
  String bits = 'source';
  String rate = 'source';
  String lufs = 'off';
  String? error;

  bool get lossless => _lossless.contains(format);

  Map<String, dynamic> build_() {
    final slug = name.text.trim().toLowerCase().replaceAll(RegExp(r'[^a-z0-9]+'), '-').replaceAll(RegExp(r'^-|-$'), '');
    final out = <String, dynamic>{'format': format};
    if (lossless && bits != 'source') out['bits'] = bits;
    if (rate != 'source') out['rate'] = int.parse(rate);
    if (!lossless) {
      final kb = int.tryParse(bitrate.text.trim());
      if (kb != null) out['bitrate'] = kb * 1000;
    }
    if (subfolder.text.trim().isNotEmpty) out['subfolder'] = subfolder.text.trim();
    return {
      'id': 'user-${slug.isEmpty ? 'preset' : slug}',
      'name': name.text.trim().isEmpty ? 'My preset' : name.text.trim(),
      'outputs': [out],
      if (lufs != 'off') 'loudness': {'lufs': double.parse(lufs), 'tp': -1.0, 'limit': false},
    };
  }

  Widget _drop(String key, String label, String value, List<String> opts, ValueChanged<String> on) => SizedBox(
        width: 170,
        child: DropdownButtonFormField<String>(
          key: Key(key),
          value: value,
          decoration: InputDecoration(labelText: label),
          dropdownColor: Studio.panel2,
          items: [for (final o in opts) DropdownMenuItem(value: o, child: Text(o))],
          onChanged: (v) => setState(() => on(v!)),
        ),
      );

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: const Text('New preset', style: TextStyle(fontSize: 16)),
      content: SizedBox(
        width: 380,
        child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
          TextField(key: const Key('pe-name'), controller: name, decoration: const InputDecoration(labelText: 'Name')),
          const SizedBox(height: 12),
          Wrap(spacing: 12, runSpacing: 12, children: [
            _drop('pe-format', 'Format', format, _formats, (v) => format = v),
            if (lossless) _drop('pe-bits', 'Bit depth', bits, ['source', '16', '24', '32', 'f32'], (v) => bits = v),
            if (!lossless)
              SizedBox(
                width: 170,
                child: TextField(key: const Key('pe-bitrate'), controller: bitrate, decoration: const InputDecoration(labelText: 'Bitrate (kb/s)')),
              ),
            _drop('pe-rate', 'Sample rate', rate, ['source', '44100', '48000', '88200', '96000'], (v) => rate = v),
            _drop('pe-lufs', 'Loudness (LUFS)', lufs, ['off', '-14', '-16', '-18', '-23'], (v) => lufs = v),
            SizedBox(width: 170, child: TextField(key: const Key('pe-subfolder'), controller: subfolder, decoration: const InputDecoration(labelText: 'Sub-folder (optional)'))),
          ]),
          if (error != null) Padding(padding: const EdgeInsets.only(top: 10), child: Text(error!, key: const Key('pe-error'), style: const TextStyle(color: Studio.err, fontSize: 12))),
        ]),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('Cancel')),
        FilledButton(
          key: const Key('pe-save'),
          onPressed: () {
            final e = widget.c.savePreset(build_());
            if (e == null) {
              Navigator.of(context).pop();
            } else {
              setState(() => error = e);
            }
          },
          child: const Text('Save'),
        ),
      ],
    );
  }
}
