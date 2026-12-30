package app.hive.android

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import java.net.HttpURLConnection
import java.net.URL

/**
 * Hive for Android follows GitHub's build (android.yml publishes Hive-Android.apk and `android-version` to the `latest`
 * release on every change to android/). Android asks the owner to confirm each install of an app from outside the Play
 * Store, so the app downloads the newer build and hands it to Android's installer.
 */
object Update {
    private fun get(name: String): HttpURLConnection =
        (URL("$RELEASES/$name").openConnection() as HttpURLConnection).apply { connectTimeout = 15_000; readTimeout = 60_000 }

    /** The newest build's version, when it isn't this one; null when disabled (store builds), current, unknown, or local. */
    fun available(): String? {
        if (!BuildConfig.SELF_UPDATE) return null
        val mine = BuildConfig.HIVE_VERSION
        val latest = runCatching { get("android-version").inputStream.bufferedReader().use { it.readText().trim() } }.getOrNull()
        return latest?.takeIf { shouldCheck(BuildConfig.SELF_UPDATE, it, mine) }
    }

    /** Versions are commit hashes, maybe abbreviated differently: the same when either starts with the other. */
    fun newer(latest: String, mine: String): Boolean =
        mine != "dev" && latest.length >= 7 && !latest.startsWith(mine) && !mine.startsWith(latest)

    fun shouldCheck(selfUpdate: Boolean, latest: String, mine: String): Boolean =
        selfUpdate && newer(latest, mine)

    /** Download the newest build and give it to Android's installer, which asks the owner to confirm. */
    fun install(c: Context) {
        val installer = c.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        val id = installer.createSession(params)
        installer.openSession(id).use { s ->
            get("Hive-Android.apk").inputStream.use { input ->
                s.openWrite("hive.apk", 0, -1).use { out -> input.copyTo(out); s.fsync(out) }
            }
            val done = PendingIntent.getBroadcast(c, id, Intent(c, Installed::class.java),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE)
            s.commit(done.intentSender)
        }
    }

    /** Android's answer: it needs the owner's OK (shown here), or the install ended. */
    class Installed : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            when (i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    @Suppress("DEPRECATION")
                    (i.getParcelableExtra<Intent>(Intent.EXTRA_INTENT))?.let { c.startActivity(it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                }
                PackageInstaller.STATUS_SUCCESS -> {}
                else -> Node.status("The update didn't install: ${i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "unknown reason"}")
            }
        }
    }
}
