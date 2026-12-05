// Generated only inside the managed Android project. Firebase's auto-init is
// distinct from Expo's auto-server registration; never enables analytics.
module.exports = `package app.synchord.mobile

import com.facebook.react.ReactPackage
import com.facebook.react.bridge.NativeModule
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod
import com.facebook.react.bridge.Promise
import com.facebook.react.uimanager.ViewManager
import com.google.firebase.messaging.FirebaseMessaging

class SynchordNotificationControl(context: ReactApplicationContext) : ReactContextBaseJavaModule(context) {
  override fun getName() = "SynchordNotificationControl"
  @ReactMethod
  fun setAutoInitEnabled(enabled: Boolean, promise: Promise) {
    try {
      FirebaseMessaging.getInstance().isAutoInitEnabled = enabled
      promise.resolve(null)
    } catch (_: Exception) {
      promise.reject("notification_configuration", "Android notification configuration unavailable")
    }
  }
}
class SynchordNotificationControlPackage : ReactPackage {
  override fun createNativeModules(context: ReactApplicationContext): List<NativeModule> = listOf(SynchordNotificationControl(context))
  override fun createViewManagers(context: ReactApplicationContext): List<ViewManager<*, *>> = emptyList()
}
`;
