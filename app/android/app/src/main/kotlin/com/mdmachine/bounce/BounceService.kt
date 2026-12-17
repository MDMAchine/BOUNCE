// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log

/**
 * Foreground service (type mediaProcessing) that owns the engine through JNI, so the queue
 * survives the Flutter UI dying (SPEC.md:45). Slice 1: loads the stub engine and idles.
 */
class BounceService : Service() {
    companion object {
        private const val TAG = "BounceService"
        private const val CHANNEL = "bounce_queue"
        private const val NOTE_ID = 1

        /** Null until the service has created and probed the engine. */
        @Volatile
        var engineInfo: String? = null
            private set
    }

    override fun onCreate() {
        super.onCreate()
        val info = BounceNative.describe()
        engineInfo = info
        Log.i(TAG, "engine $info")
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, "BOUNCE queue", NotificationManager.IMPORTANCE_LOW)
        )
        val note: Notification = Notification.Builder(this, CHANNEL)
            .setContentTitle("BOUNCE")
            .setContentText("Queue idle")
            .setSmallIcon(R.mipmap.ic_launcher)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 35) {
            startForeground(NOTE_ID, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING)
        } else {
            startForeground(NOTE_ID, note)
        }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
