// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import 'package:flutter/material.dart';

/// BOUNCE "machined studio" palette: graphite panels, hairline borders, one amber accent.
class Studio {
  static const bg = Color(0xFF0F1113);
  static const panel = Color(0xFF16191D);
  static const panel2 = Color(0xFF1D2126);
  static const border = Color(0xFF2A2F36);
  static const text = Color(0xFFE6E8EB);
  static const dim = Color(0xFF8A929C);
  static const accent = Color(0xFFE8A33D);
  static const ok = Color(0xFF5FB37A);
  static const err = Color(0xFFE05D5D);
  static const run = Color(0xFF5BA4D9);
  static const mono = 'Consolas';

  static Color stateColor(String s) => switch (s) {
        'done' => ok,
        'failed' => err,
        'running' => run,
        'staged' => accent,
        'skipped' || 'cancelled' => dim,
        _ => text,
      };

  static ThemeData theme() {
    final base = ThemeData.dark(useMaterial3: true);
    return base.copyWith(
      scaffoldBackgroundColor: bg,
      colorScheme: base.colorScheme.copyWith(primary: accent, secondary: accent, surface: panel, onSurface: text, error: err),
      dividerColor: border,
      textTheme: base.textTheme.apply(bodyColor: text, displayColor: text, fontFamily: 'Segoe UI'),
      iconTheme: const IconThemeData(color: dim, size: 18),
      tooltipTheme: const TooltipThemeData(
        decoration: BoxDecoration(color: panel2, border: Border.fromBorderSide(BorderSide(color: border))),
        textStyle: TextStyle(color: text, fontSize: 12),
      ),
      inputDecorationTheme: const InputDecorationTheme(
        isDense: true,
        filled: true,
        fillColor: panel2,
        border: OutlineInputBorder(borderSide: BorderSide(color: border)),
        enabledBorder: OutlineInputBorder(borderSide: BorderSide(color: border)),
        focusedBorder: OutlineInputBorder(borderSide: BorderSide(color: accent)),
        labelStyle: TextStyle(color: dim),
      ),
      dialogTheme: const DialogThemeData(backgroundColor: panel, shape: RoundedRectangleBorder(side: BorderSide(color: border))),
    );
  }
}
