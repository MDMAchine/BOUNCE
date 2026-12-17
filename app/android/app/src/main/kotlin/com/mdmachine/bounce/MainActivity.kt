// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

import android.content.Intent
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/** Flutter host. The UI reaches the engine only through BounceService (SPEC.md:53). */
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "com.mdmachine.bounce/service")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> try {
                        startForegroundService(Intent(this, BounceService::class.java))
                        result.success(null)
                    } catch (t: Throwable) {
                        result.error("start_failed", t.toString(), null)
                    }
                    "engineInfo" -> result.success(BounceService.engineInfo)
                    else -> result.notImplemented()
                }
            }
    }
}
