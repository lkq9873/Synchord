// Expo Sharing keeps one mutable latest Intent. Snapshots and acknowledgements
// run on Android's UI thread, alongside the SDK's activity callbacks. Never
// clear a newer Intent after an older snapshot's asynchronous encrypted save.
module.exports = `package app.synchord.mobile

import android.content.Intent
import android.net.Uri
import android.os.Build
import com.facebook.react.ReactPackage
import com.facebook.react.bridge.*
import com.facebook.react.uimanager.ViewManager
import expo.modules.sharing.SharingSingleton
import java.util.UUID
import java.util.concurrent.Executors

class SynchordShareIntake(context: ReactApplicationContext) : ReactContextBaseJavaModule(context) {
  private val receipts = SynchordShareReceipts<Intent> { UUID.randomUUID().toString() }
  private val parser = Executors.newSingleThreadExecutor()
  override fun getName() = "SynchordShareIntake"
  private fun failed(promise: Promise) = promise.reject("share_read", "Could not read the shared content")

  @ReactMethod
  fun peek(promise: Promise) {
    UiThreadUtil.runOnUiThread {
      try {
        val intent = SharingSingleton.intent
        if (intent == null) { promise.resolve(null); return@runOnUiThread }
        val captured = receipts.capture(intent)
        val copy = Intent(intent)
        // Provider MIME queries must not block the activity's main thread.
        parser.execute {
          try {
            val result = Arguments.createMap()
            result.putString("id", captured.id)
            result.putArray("payloads", parse(copy))
            promise.resolve(result)
          } catch (_: Exception) { failed(promise) }
        }
      } catch (_: Exception) { failed(promise) }
    }
  }

  @ReactMethod
  fun acknowledge(id: String, promise: Promise) {
    UiThreadUtil.runOnUiThread {
      if (receipts.acknowledge(id, SharingSingleton.intent) { SharingSingleton.intent = null }) promise.resolve(null)
      else failed(promise)
    }
  }

  @ReactMethod
  fun clear(promise: Promise) {
    UiThreadUtil.runOnUiThread {
      SharingSingleton.intent = null
      receipts.clear()
      promise.resolve(null)
    }
  }

  private fun payload(value: String, type: String, mime: String): WritableMap = Arguments.createMap().apply {
    putString("value", value); putString("shareType", type); putString("mimeType", mime)
  }
  private fun invalid(): WritableArray = Arguments.createArray().apply { pushMap(payload("", "file", "application/octet-stream")) }
  private fun text(intent: Intent): String? {
    val value = intent.getCharSequenceExtra(Intent.EXTRA_TEXT) ?: return null
    // A bounded invalid text marker gives the regular inbox's shorten/re-share
    // error without copying an unbounded CharSequence across the bridge.
    if (value.length > 32768) return "\\u0000"
    return value.toString()
  }
  private fun parse(intent: Intent): WritableArray {
    val type = intent.type ?: return invalid()
    if (intent.action == Intent.ACTION_SEND && type == "text/plain") {
      return Arguments.createArray().apply { pushMap(payload(text(intent) ?: "", "text", "text/plain")) }
    }
    if (!type.startsWith("image/") || intent.action !in listOf(Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE)) return invalid()
    val uris: List<Uri> = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
      if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java) ?: emptyList()
      else { @Suppress("DEPRECATION") val values = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM); values ?: emptyList() }
    } else {
      val uri = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        else { @Suppress("DEPRECATION") val value = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM); value }
      listOfNotNull(uri)
    }
    if (uris.isEmpty() || uris.size > 8 || uris.any { it.scheme != "content" || it.authority.isNullOrEmpty() || it.userInfo != null || it.fragment != null || it.toString().length > 4096 }) return invalid()
    val result = Arguments.createArray()
    // Preserve an image share's caption, which the SDK's raw parser omits.
    text(intent)?.takeIf { it.isNotEmpty() }?.let { result.pushMap(payload(it, "text", "text/plain")) }
    for (uri in uris) {
      val mime = reactApplicationContext.contentResolver.getType(uri) ?: type
      result.pushMap(payload(uri.toString(), "image", mime))
    }
    return result
  }
  override fun invalidate() { parser.shutdownNow(); super.invalidate() }
}

class SynchordShareIntakePackage : ReactPackage {
  override fun createNativeModules(context: ReactApplicationContext): List<NativeModule> = listOf(SynchordShareIntake(context))
  override fun createViewManagers(context: ReactApplicationContext): List<ViewManager<*, *>> = emptyList()
}
`;
