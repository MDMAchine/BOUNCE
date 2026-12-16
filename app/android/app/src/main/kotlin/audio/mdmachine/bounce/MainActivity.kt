package audio.mdmachine.bounce

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/** Flutter UI talks only to [BounceService] over this channel; it never calls the engine directly (SPEC.md section 2). */
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "bounce/service").setMethodCallHandler { call, result ->
            when (call.method) {
                "enqueue" -> {
                    val inputs = ArrayList(call.argument<List<String>>("inputs").orEmpty())
                    BounceService.enqueue(this, inputs, call.argument<String>("preset") ?: "default")
                    result.success(inputs.size)
                }
                "snapshot" -> result.success(BounceService.queue(this).snapshot().map {
                    mapOf("id" to it.id, "batch" to it.batch, "input" to it.input, "preset" to it.preset, "state" to it.state.name, "error" to it.error)
                })
                "pause" -> { BounceService.queue(this).softStop(); result.success(null) }
                else -> result.notImplemented()
            }
        }
    }
}
