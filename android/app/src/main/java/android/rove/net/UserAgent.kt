package android.rove.net

/** Maps profile device to the Roblox client User-Agent token used on wire. */
object UserAgent {
    fun ForDevice(Device: String?): String {
        val D = (Device ?: "macos").lowercase()
        return when (D) {
            "windows" ->
                "Roblox/WinInet RobloxApp/0.661.0.6610720 (GlobalDist; RobloxDirectDownload) WindowsPlayer"
            "android" ->
                "Roblox/AndroidApp RobloxApp/2.661.0.6610720 (GlobalDist; GooglePlayStore) AndroidApp"
            "ios" ->
                "Roblox/iPhoneApp RobloxApp/2.661.0.6610720 (GlobalDist; AppStore) iPhoneApp"
            else ->
                "Roblox/MacPlayer RobloxApp/0.661.0.6610720 (GlobalDist; RobloxDirectDownload) MacPlayer"
        }
    }

    fun NormalizeDevice(Raw: String?): String {
        val D = (Raw ?: "macos").lowercase().trim()
        return when (D) {
            "windows", "win", "windowsplayer" -> "windows"
            "android", "androidapp" -> "android"
            "ios", "iphone", "iphoneapp" -> "ios"
            else -> "macos"
        }
    }
}
