// Called only on Android's UI thread by the native bridge. The pure identity
// agreement is also compiled/run in an owned JVM fixture before landing.
module.exports = `package app.synchord.mobile

class SynchordShareReceipts<T : Any>(private val uuid: () -> String) {
  data class Captured<T>(val id: String, val original: T)
  private var captured: Captured<T>? = null
  fun capture(original: T): Captured<T> = captured?.takeIf { it.original === original }
    ?: Captured(uuid(), original).also { captured = it }
  fun acknowledge(id: String, latest: T?, clear: () -> Unit): Boolean {
    val saved = captured ?: return false
    if (saved.id != id) return false
    if (latest === saved.original) clear()
    captured = null
    return true
  }
  fun clear() { captured = null }
}
`;
