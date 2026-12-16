// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'controller.dart';
import 'engine.dart';
import 'preset_editor.dart';
import 'theme.dart';

/// Footer credit. Plain text plus one click target; nothing is fetched or sent.
const brandUrl = 'https://mdmachine.audio';
const brandText = 'Built by MDMAchine Audio - mdmachine.audio';

/// Opens a URL in the default browser. No plugins: explorer.exe hands http(s) URLs to the
/// browser. Swappable so widget tests can check the URL without launching anything.
void Function(String url) openUrl = (url) {
  Process.start('explorer.exe', [url]);
};

/// The runner (windows/runner/flutter_window.cpp) sends Explorer drag-and-drop here.
const dropChannel = MethodChannel('bounce/drop');

class HomePage extends StatefulWidget {
  const HomePage({super.key, required this.controller, this.pick = pickFiles});
  final QueueController controller;
  final Future<List<String>> Function() pick;

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> {
  QueueController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    dropChannel.setMethodCallHandler((call) async {
      if (call.method == 'drop') {
        c.addPaths((call.arguments as List).cast<String>());
      }
      return null;
    });
  }

  @override
  void dispose() {
    dropChannel.setMethodCallHandler(null);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: c,
      builder: (context, _) => Scaffold(
        body: Column(children: [
          _TopBar(c: c, pick: widget.pick),
          const Divider(height: 1),
          Expanded(
            child: Row(children: [
              SizedBox(width: 290, child: _PresetRail(c: c)),
              const VerticalDivider(width: 1),
              Expanded(child: _QueueView(c: c)),
            ]),
          ),
          const Divider(height: 1),
          _StatusBar(c: c),
        ]),
      ),
    );
  }
}

class _TopBar extends StatelessWidget {
  const _TopBar({required this.c, required this.pick});
  final QueueController c;
  final Future<List<String>> Function() pick;

  Widget _chip(String label, int n, Color col) => Container(
        margin: const EdgeInsets.only(left: 8),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
        decoration: BoxDecoration(color: Studio.panel2, border: Border.all(color: Studio.border), borderRadius: BorderRadius.circular(3)),
        child: Text('$label $n', style: TextStyle(color: n > 0 ? col : Studio.dim, fontFamily: Studio.mono, fontSize: 12)),
      );

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(builder: (context, box) {
      // Narrow windows: icon-only buttons; the subtitle ellipsizes and the chips scroll.
      final compact = box.maxWidth < 1300;
      return Container(
        height: 56,
        color: Studio.panel,
        padding: const EdgeInsets.symmetric(horizontal: 16),
        child: Row(children: [
          const Text('BOUNCE', style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700, letterSpacing: 6, color: Studio.accent)),
          const SizedBox(width: 14),
          const Flexible(
            child: Text('offline audio converter', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: Studio.dim, fontSize: 12)),
          ),
          Expanded(
            flex: 3,
            child: SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              reverse: true,
              child: Row(children: [
                _chip('queued', c.count('pending') + c.count('staged'), Studio.text),
                _chip('running', c.count('running'), Studio.run),
                _chip('done', c.count('done'), Studio.ok),
                _chip('failed', c.count('failed'), Studio.err),
              ]),
            ),
          ),
          const SizedBox(width: 12),
          _BarButton(key: const Key('add-files'), compact: compact, icon: Icons.add, label: 'Add files', onTap: () async => c.addPaths(await pick())),
          _BarButton(
            key: const Key('pause'),
            compact: compact,
            icon: c.paused ? Icons.play_arrow : Icons.pause,
            label: c.paused ? 'Resume' : 'Pause',
            onTap: c.togglePause,
            accent: c.paused,
          ),
          _BarButton(key: const Key('clear-finished'), compact: compact, icon: Icons.cleaning_services_outlined, label: 'Clear finished', onTap: c.clearFinished),
        ]),
      );
    });
  }
}

class _BarButton extends StatelessWidget {
  const _BarButton({super.key, required this.icon, required this.label, required this.onTap, this.accent = false, this.compact = false});
  final IconData icon;
  final String label;
  final VoidCallback onTap;
  final bool accent;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final col = accent ? Studio.accent : Studio.text;
    final style = OutlinedButton.styleFrom(
      side: BorderSide(color: accent ? Studio.accent : Studio.border),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(3)),
      padding: EdgeInsets.symmetric(horizontal: compact ? 8 : 12, vertical: 14),
      minimumSize: const Size(36, 36),
    );
    return Padding(
      padding: const EdgeInsets.only(left: 6),
      child: Tooltip(
        message: label,
        child: compact
            ? OutlinedButton(onPressed: onTap, style: style, child: Icon(icon, size: 16, color: col))
            : OutlinedButton.icon(onPressed: onTap, icon: Icon(icon, size: 16, color: col), label: Text(label, style: TextStyle(color: col, fontSize: 13)), style: style),
      ),
    );
  }
}

class _PresetRail extends StatelessWidget {
  const _PresetRail({required this.c});
  final QueueController c;

  @override
  Widget build(BuildContext context) {
    return Container(
      color: Studio.panel,
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        const Padding(
          padding: EdgeInsets.fromLTRB(16, 14, 16, 8),
          child: Text('PRESETS', style: TextStyle(color: Studio.dim, fontSize: 11, letterSpacing: 2)),
        ),
        Expanded(
          child: ListView(
            children: [
              for (final p in c.presets)
                InkWell(
                  key: Key('preset-${p.id}'),
                  onTap: () => c.selectPreset(p.id),
                  child: Container(
                    padding: const EdgeInsets.fromLTRB(13, 9, 8, 9),
                    decoration: BoxDecoration(
                      color: c.selectedPreset == p.id ? Studio.panel2 : null,
                      border: Border(left: BorderSide(color: c.selectedPreset == p.id ? Studio.accent : Colors.transparent, width: 3)),
                    ),
                    child: Row(children: [
                      Expanded(
                        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                          Text(p.name, style: const TextStyle(fontSize: 13)),
                          Text(p.builtin ? p.id : '${p.id} (yours)', style: const TextStyle(color: Studio.dim, fontSize: 11, fontFamily: Studio.mono)),
                        ]),
                      ),
                      if (!p.builtin)
                        IconButton(
                          key: Key('delete-preset-${p.id}'),
                          tooltip: 'Delete preset',
                          icon: const Icon(Icons.close, size: 16),
                          onPressed: () => c.deletePreset(p.id),
                        ),
                    ]),
                  ),
                ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.all(12),
          child: OutlinedButton.icon(
            key: const Key('new-preset'),
            onPressed: () => showDialog(context: context, builder: (_) => PresetEditor(c: c)),
            icon: const Icon(Icons.tune, size: 16),
            label: const Text('New preset'),
            style: OutlinedButton.styleFrom(side: const BorderSide(color: Studio.border), shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(3))),
          ),
        ),
      ]),
    );
  }
}

class _QueueView extends StatelessWidget {
  const _QueueView({required this.c});
  final QueueController c;

  @override
  Widget build(BuildContext context) {
    if (c.items.isEmpty) {
      return const Center(
        child: Column(mainAxisSize: MainAxisSize.min, children: [
          Icon(Icons.graphic_eq, size: 48, color: Studio.border),
          SizedBox(height: 12),
          Text('Drop audio or video files here', style: TextStyle(fontSize: 16)),
          SizedBox(height: 6),
          Text('or right-click them in Explorer and choose BOUNCE', style: TextStyle(color: Studio.dim)),
        ]),
      );
    }
    return ListView.separated(
      padding: const EdgeInsets.symmetric(vertical: 6),
      itemCount: c.items.length,
      separatorBuilder: (_, _) => const Divider(height: 1, indent: 16, endIndent: 16),
      itemBuilder: (_, i) => _Row(c: c, it: c.items[i]),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.c, required this.it});
  final QueueController c;
  final QueueItem it;

  Widget _act(String key, IconData icon, String tip, VoidCallback onTap) =>
      IconButton(key: Key('$key-${it.id}'), tooltip: tip, icon: Icon(icon, size: 18), onPressed: onTap, visualDensity: VisualDensity.compact);

  @override
  Widget build(BuildContext context) {
    final detail = it.error ?? (it.summary.isNotEmpty ? it.summary : it.input);
    return Padding(
      key: Key('row-${it.id}'),
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
      child: Row(children: [
        SizedBox(
          width: 86,
          child: Text(it.state.toUpperCase(),
              key: Key('state-${it.id}'), style: TextStyle(color: Studio.stateColor(it.state), fontFamily: Studio.mono, fontSize: 12, letterSpacing: 1)),
        ),
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(it.name, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 14)),
            const SizedBox(height: 3),
            if (it.progress != null)
              LinearProgressIndicator(value: it.progress, minHeight: 3, color: Studio.run, backgroundColor: Studio.border)
            else
              Text(detail, overflow: TextOverflow.ellipsis, style: TextStyle(color: it.error != null ? Studio.err : Studio.dim, fontSize: 12)),
          ]),
        ),
        const SizedBox(width: 12),
        SizedBox(
          width: 110,
          child: Text(it.preset.isEmpty ? 'choose preset' : it.preset,
              style: TextStyle(color: it.preset.isEmpty ? Studio.accent : Studio.dim, fontFamily: Studio.mono, fontSize: 12)),
        ),
        SizedBox(
          width: 34,
          child: Text(it.priority != 0 ? (it.priority > 0 ? '+${it.priority}' : '${it.priority}') : '',
              key: Key('prio-${it.id}'), style: const TextStyle(color: Studio.accent, fontFamily: Studio.mono, fontSize: 12)),
        ),
        if (it.state == 'pending' || it.state == 'staged') ...[
          _act('prio-up', Icons.arrow_upward, 'Raise priority', () => c.setPriority(it.id, it.priority + 1)),
          _act('prio-down', Icons.arrow_downward, 'Lower priority', () => c.setPriority(it.id, it.priority - 1)),
        ],
        if (it.state == 'staged') _act('start', Icons.play_arrow, 'Start with the selected preset', () => c.start(it.id)),
        if (it.state == 'pending' || it.state == 'staged' || it.state == 'running')
          _act('skip', it.state == 'running' ? Icons.stop : Icons.block, it.state == 'running' ? 'Cancel' : 'Skip', () => c.skip(it.id)),
        if (it.finished && it.preset.isNotEmpty) _act('retry', Icons.refresh, 'Run again', () => c.retry(it.id)),
      ]),
    );
  }
}

class _StatusBar extends StatelessWidget {
  const _StatusBar({required this.c});
  final QueueController c;

  @override
  Widget build(BuildContext context) {
    final msgs = <String>[
      if (c.resumed > 0) 'resumed ${c.resumed} interrupted item(s)',
      if (c.lastError != null) c.lastError!,
    ];
    return Container(
      height: 28,
      color: Studio.panel,
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Row(children: [
        Flexible(
          flex: 3,
          child: Text(c.licence,
              key: const Key('licence'), maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: Studio.dim, fontSize: 11, fontFamily: Studio.mono)),
        ),
        const SizedBox(width: 16),
        if (msgs.isNotEmpty)
          Flexible(
            flex: 2,
            child: Text(msgs.join('  |  '),
                maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: c.lastError != null ? Studio.err : Studio.accent, fontSize: 11)),
          ),
        const Spacer(),
        Flexible(
          flex: 2,
          child: Text('BOUNCE ${c.version}  |  no ads, no telemetry',
              maxLines: 1, overflow: TextOverflow.ellipsis, textAlign: TextAlign.right, style: const TextStyle(color: Studio.dim, fontSize: 11)),
        ),
        const SizedBox(width: 12),
        const _BrandLink(),
      ]),
    );
  }
}

/// Subtle footer credit: dim text, underlined on hover, opens [brandUrl].
class _BrandLink extends StatefulWidget {
  const _BrandLink();

  @override
  State<_BrandLink> createState() => _BrandLinkState();
}

class _BrandLinkState extends State<_BrandLink> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) => Tooltip(
        message: brandUrl,
        child: MouseRegion(
          cursor: SystemMouseCursors.click,
          onEnter: (_) => setState(() => _hover = true),
          onExit: (_) => setState(() => _hover = false),
          child: GestureDetector(
            key: const Key('brand_link'),
            onTap: () => openUrl(brandUrl),
            child: Semantics(
              link: true,
              child: Text(brandText,
                  maxLines: 1,
                  style: TextStyle(
                      color: _hover ? Studio.accent : Studio.dim,
                      fontSize: 11,
                      decoration: _hover ? TextDecoration.underline : TextDecoration.none)),
            ),
          ),
        ),
      );
}
