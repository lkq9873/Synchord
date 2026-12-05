package app.synchord.mobile

// Compiled with the generated production helper and the cached Windows Kotlin
// compiler. Exercises object identity without pretending to emulate Android.
fun main() {
  data class IntentValue(val text: String)
  var serial = 0
  val receipts = SynchordShareReceipts<IntentValue> { "receipt-${++serial}" }
  val first = IntentValue("Identical shared text")
  var latest: IntentValue? = first
  val captured = receipts.capture(first)
  check(receipts.capture(first).id == captured.id) // Effect replay, same Intent.
  latest = IntentValue(first.text)
  check(latest == first && latest !== first)
  check(receipts.acknowledge(captured.id, latest) { latest = null })
  check(latest != null) // Older save must preserve the newer identical Intent.
  val second = receipts.capture(latest!!)
  check(second.id != captured.id)
  check(!receipts.acknowledge(captured.id, latest) { latest = null })
  check(latest === second.original) // A stale acknowledgement cannot clear it.
  check(receipts.acknowledge(second.id, latest) { latest = null })
  check(latest == null)
  val beforeForget = receipts.capture(first)
  receipts.clear()
  latest = IntentValue("New pairing's share")
  val afterForget = receipts.capture(latest!!)
  check(!receipts.acknowledge(beforeForget.id, latest) { latest = null })
  check(latest === afterForget.original)
  check(receipts.acknowledge(afterForget.id, latest) { latest = null })
  check(latest == null)
  println("6 native share receipt checks passed")
}
