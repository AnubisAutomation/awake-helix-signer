// "Check account connections" on Android: the watched accounts (addresses and
// their last seen state; never a key) are kept in the app's private
// preferences, a WorkManager job reads each account's code every 15 minutes
// (network required), and an account that was delegated to one of the reviewed
// Diamonds and no longer is gets one local notification. Tapping it opens the
// website's dashboard. The app reads and writes the same list from Rust.
package com.sivilization.anubisauto.accountwatch

import android.Manifest
import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.IOException
import java.math.BigDecimal
import java.math.BigInteger
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.json.JSONObject

@InvokeArg
class ConfigureArgs {
    var rpc: String = ""
    var ours: List<String> = listOf()
    var dashboard: String = ""
    var agent: String = ""
}

@InvokeArg
class SaveArgs {
    var json: String = ""
}

@InvokeArg
class TextsArgs {
    var title: String = ""
    var body: String = ""
    var topUpTitle: String = ""
    var topUpBody: String = ""
}

@InvokeArg
class UrlArgs {
    var url: String = ""
}

/** The list, the configuration and the check, shared by the plugin and the worker. */
object AccountWatch {
    private const val PREFS = "anubisauto-signer-accountwatch"
    const val LIST = "list"
    const val RPC = "rpc"
    const val OURS = "ours"
    const val DASHBOARD = "dashboard"
    const val AGENT = "agent"
    const val TITLE = "title"
    const val BODY = "body"
    const val TOP_UP_TITLE = "topUpTitle"
    const val TOP_UP_BODY = "topUpBody"
    /** The auto top-up facet's `totalCap | sent` word in the account's storage (ERC-7201 slot + 3). */
    private const val TOP_UP_TOTALS_SLOT = "0x9ceee37686bdbae6fdd07693bfd4ff3bee7d787f8fab3c3ef52998526c1da03"
    private const val DEFAULT_TOP_UP_TITLE = "Auto top-up sent"
    private const val DEFAULT_TOP_UP_BODY = "{amount} DAI moved from account {address} to its gas wallet."
    /** The token Firebase gave this install (the website pushes to it, bots.app_push). */
    const val PUSH_TOKEN = "pushToken"
    private const val WORK = "anubisauto-signer-accountwatch"
    private const val CHANNEL = "accountwatch"
    private const val DEFAULT_TITLE = "Anubis Automation stopped"
    private const val DEFAULT_BODY = "Another platform changed the connection of account {address}. Tap here to reconnect it."
    private const val DEFAULT_DASHBOARD = "https://anubis.sivilization.com/dashboard"

    // Before 0.8.1 this plugin was "walletwatch" ("wallet" was taken out of
    // the app's names): its storage, periodic work and notification channel
    // had that name. migrate() moves the storage over once, then drops the old
    // work and channel. Remove once no 0.8.0 or older app is left.
    private const val LEGACY_PREFS = "anubisauto-signer-walletwatch"
    private const val LEGACY_WORK = "anubisauto-signer-walletwatch"
    private const val LEGACY_CHANNEL = "walletwatch"

    @Volatile
    private var migrated = false

    fun prefs(context: Context): SharedPreferences {
        migrate(context)
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    }

    /** Move the pre-0.8.1 list and settings to this plugin's storage (once; a newer list is never replaced). */
    @Synchronized
    private fun migrate(context: Context) {
        if (migrated) return
        migrated = true
        val app = context.applicationContext
        val legacy = app.getSharedPreferences(LEGACY_PREFS, Context.MODE_PRIVATE)
        val old = legacy.all
        if (old.isEmpty()) return
        val current = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (current.all.isEmpty()) {
            val edit = current.edit()
            for ((key, value) in old) {
                when (value) {
                    is String -> edit.putString(key, value)
                    is Boolean -> edit.putBoolean(key, value)
                    is Int -> edit.putInt(key, value)
                    is Long -> edit.putLong(key, value)
                    is Float -> edit.putFloat(key, value)
                    is Set<*> -> edit.putStringSet(key, value.filterIsInstance<String>().toSet())
                }
            }
            edit.commit()
        }
        legacy.edit().clear().commit()
        if (Build.VERSION.SDK_INT >= 24) app.deleteSharedPreferences(LEGACY_PREFS)
        // The old periodic work names a worker class that no longer exists.
        WorkManager.getInstance(app).cancelUniqueWork(LEGACY_WORK)
        if (Build.VERSION.SDK_INT >= 26) app.getSystemService(NotificationManager::class.java)?.deleteNotificationChannel(LEGACY_CHANNEL)
        schedule(app)
    }

    private fun parse(text: String?): JSONObject =
        try { JSONObject(text ?: "{}") } catch (error: Exception) { JSONObject() }

    /** Start (or stop) the periodic check so that it runs exactly while something is watched. */
    fun schedule(context: Context) {
        val prefs = prefs(context)
        val list = parse(prefs.getString(LIST, null))
        val watched = (list.optJSONArray("entries")?.length() ?: 0) > 0
        val active = list.optBoolean("enabled", true) && watched && !prefs.getString(RPC, "").isNullOrEmpty()
        val manager = WorkManager.getInstance(context.applicationContext)
        if (active) {
            val request = PeriodicWorkRequest.Builder(AccountWatchWorker::class.java, 15, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            manager.enqueueUniquePeriodicWork(WORK, ExistingPeriodicWorkPolicy.KEEP, request)
        } else {
            manager.cancelUniqueWork(WORK)
        }
    }

    /**
     * Read each watched account's code. An account that was "ours" (delegated to
     * a reviewed Diamond) and no longer is becomes "lost": one notification
     * per change, never one per check. An account that cannot be read keeps its
     * state.
     */
    @Synchronized
    fun check(context: Context) {
        val prefs = prefs(context)
        val rpc = prefs.getString(RPC, "") ?: ""
        val ours = (prefs.getString(OURS, "") ?: "").split(",").filter { it.isNotEmpty() }
        val agent = prefs.getString(AGENT, "") ?: ""
        val before = parse(prefs.getString(LIST, null))
        if (!before.optBoolean("enabled", true) || rpc.isEmpty() || ours.isEmpty()) return
        val seen = mutableMapOf<String, Pair<String, String>>()
        val sentNow = mutableMapOf<String, BigInteger>()
        val entries = before.optJSONArray("entries") ?: JSONArray()
        for (index in 0 until entries.length()) {
            val address = entries.optJSONObject(index)?.optString("address") ?: continue
            val code = try { code(rpc, agent, address) } catch (error: Exception) { null } ?: continue
            val target = if (code.startsWith("0xef0100") && code.length == 48) "0x" + code.substring(8) else ""
            seen[address.lowercase()] = Pair(if (ours.contains(code)) "ours" else "lost", if (ours.contains(code)) "" else target)
            // The auto top-up's total sent, read from the account (never from the website).
            try { topUpSent(rpc, agent, address) } catch (error: Exception) { null }?.let { sentNow[address.lowercase()] = it }
        }
        // The app may have changed the list meanwhile: apply the readings to the list as it is now.
        val now = parse(prefs.getString(LIST, null))
        val current = now.optJSONArray("entries") ?: JSONArray()
        val lost = mutableListOf<String>()
        val topUps = mutableListOf<Pair<String, BigInteger>>()
        for (index in 0 until current.length()) {
            val entry = current.optJSONObject(index) ?: continue
            val address = entry.optString("address")
            sentNow[address.lowercase()]?.let { sent ->
                // The first reading only sets the baseline; a larger total later is a top-up.
                val before = entry.optString("topUpSent", "").toBigIntegerOrNull()
                if (before != null && sent > before) topUps.add(Pair(address, sent - before))
                entry.put("topUpSent", sent.toString())
            }
            val (state, target) = seen[address.lowercase()] ?: continue
            if (state == "lost" && entry.optString("state") == "ours") lost.add(address)
            entry.put("state", state)
            entry.put("target", target)
            entry.put("checked", System.currentTimeMillis() / 1000)
        }
        prefs.edit().putString(LIST, now.toString()).commit()
        for (address in lost) notify(context, address)
        for ((address, amount) in topUps) notifyTopUp(context, address, amount)
    }

    /** DAI (wei) the account's auto top-up has sent in all: the high 128 bits of its totals word. */
    private fun topUpSent(rpc: String, agent: String, address: String): BigInteger {
        val word = call(rpc, agent, "eth_getStorageAt", JSONArray().put(address).put(TOP_UP_TOTALS_SLOT).put("latest")).removePrefix("0x").padStart(64, '0')
        return BigInteger(word.substring(0, 32), 16)
    }

    /** One local notification per auto top-up; tapping it opens the dashboard. */
    fun notifyTopUp(context: Context, address: String, amount: BigInteger) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val prefs = prefs(context)
        val short = if (address.length > 12) address.substring(0, 6) + "…" + address.takeLast(4) else address
        val dai = BigDecimal(amount).movePointLeft(18).stripTrailingZeros().toPlainString()
        val title = prefs.getString(TOP_UP_TITLE, null)?.takeIf { it.isNotEmpty() } ?: DEFAULT_TOP_UP_TITLE
        val body = (prefs.getString(TOP_UP_BODY, null)?.takeIf { it.isNotEmpty() } ?: DEFAULT_TOP_UP_BODY)
            .replace("{address}", short)
            .replace("{amount}", dai)
        show(context, title, body, prefs.getString(DASHBOARD, null) ?: DEFAULT_DASHBOARD, "topup-" + address.lowercase() + "-" + amount.toString())
    }

    private fun code(rpc: String, agent: String, address: String): String =
        call(rpc, agent, "eth_getCode", JSONArray().put(address).put("latest"))

    private fun call(rpc: String, agent: String, method: String, params: JSONArray): String {
        val connection = URL(rpc).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = "POST"
            connection.connectTimeout = 15000
            connection.readTimeout = 20000
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", "application/json")
            connection.setRequestProperty("Accept", "application/json")
            if (agent.isNotEmpty()) connection.setRequestProperty("User-Agent", agent)
            val body = JSONObject()
                .put("jsonrpc", "2.0")
                .put("id", 1)
                .put("method", method)
                .put("params", params)
            connection.outputStream.use { it.write(body.toString().toByteArray(Charsets.UTF_8)) }
            if (connection.responseCode != 200) throw IOException("HTTP ${connection.responseCode}")
            val answer = JSONObject(connection.inputStream.bufferedReader().use { it.readText() })
            if (answer.has("error") || !answer.has("result")) throw IOException("RPC error")
            return answer.getString("result").lowercase()
        } finally {
            connection.disconnect()
        }
    }

    /** One local notification for an account another platform took; tapping it opens the dashboard. */
    fun notify(context: Context, address: String) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val prefs = prefs(context)
        val title = prefs.getString(TITLE, null) ?: DEFAULT_TITLE
        val short = if (address.length > 12) address.substring(0, 6) + "…" + address.takeLast(4) else address
        val body = (prefs.getString(BODY, null) ?: DEFAULT_BODY).replace("{address}", short)
        // The website's alert for the same change has this tag: one replaces the other.
        show(context, title, body, prefs.getString(DASHBOARD, null) ?: DEFAULT_DASHBOARD, "delegation-" + address.lowercase())
    }

    /** The channel the alerts use (created once; Android shows pushed alerts in it too). */
    fun channel(context: Context) {
        if (Build.VERSION.SDK_INT >= 26) {
            val title = prefs(context).getString(TITLE, null) ?: DEFAULT_TITLE
            val channel = NotificationChannel(CHANNEL, title, NotificationManager.IMPORTANCE_HIGH)
            context.getSystemService(NotificationManager::class.java)?.createNotificationChannel(channel)
        }
    }

    /** One alert; tapping it opens `url` (the website). `tag`: one alert per account and kind. */
    fun show(context: Context, title: String, body: String, url: String, tag: String) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        channel(context)
        val open = Intent(Intent.ACTION_VIEW, Uri.parse(url.ifEmpty { DEFAULT_DASHBOARD }))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val tap = PendingIntent.getActivity(
            context, tag.hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_accountwatch)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build()
        try {
            // By tag, as Firebase shows a pushed alert in the background (id 0): the same tag replaces it.
            NotificationManagerCompat.from(context).notify(tag, 0, notification)
        } catch (error: SecurityException) {
            // Notifications are not allowed: the app shows the notice when it opens.
        }
    }
}

/** The website's alerts (bots.app_push) through Firebase: shown like the app's own while it runs. */
class AccountPushService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        AccountWatch.prefs(applicationContext).edit().putString(AccountWatch.PUSH_TOKEN, token).apply()
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val notification = message.notification ?: return
        AccountWatch.show(
            applicationContext, notification.title ?: "", notification.body ?: "",
            message.data["url"] ?: "", message.data["tag"] ?: (notification.title ?: "")
        )
    }
}

/** The periodic background check (WorkManager runs it off the main thread). */
class AccountWatchWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        AccountWatch.check(applicationContext)
        return Result.success()
    }
}

@TauriPlugin(permissions = [Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")])
class AccountwatchPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun configure(invoke: Invoke) {
        val args = invoke.parseArgs(ConfigureArgs::class.java)
        AccountWatch.prefs(activity).edit()
            .putString(AccountWatch.RPC, args.rpc)
            .putString(AccountWatch.OURS, args.ours.joinToString(",") { it.lowercase() })
            .putString(AccountWatch.DASHBOARD, args.dashboard)
            .putString(AccountWatch.AGENT, args.agent)
            .commit()
        AccountWatch.schedule(activity)
        invoke.resolve()
    }

    @Command
    fun load(invoke: Invoke) {
        val result = JSObject()
        result.put("json", AccountWatch.prefs(activity).getString(AccountWatch.LIST, "") ?: "")
        invoke.resolve(result)
    }

    @Command
    fun save(invoke: Invoke) {
        val args = invoke.parseArgs(SaveArgs::class.java)
        AccountWatch.prefs(activity).edit().putString(AccountWatch.LIST, args.json).commit()
        AccountWatch.schedule(activity)
        invoke.resolve()
    }

    @Command
    fun setTexts(invoke: Invoke) {
        val args = invoke.parseArgs(TextsArgs::class.java)
        val edit = AccountWatch.prefs(activity).edit().putString(AccountWatch.TITLE, args.title).putString(AccountWatch.BODY, args.body)
        if (args.topUpTitle.isNotEmpty()) edit.putString(AccountWatch.TOP_UP_TITLE, args.topUpTitle)
        if (args.topUpBody.isNotEmpty()) edit.putString(AccountWatch.TOP_UP_BODY, args.topUpBody)
        edit.commit()
        invoke.resolve()
    }

    @Command
    fun requestPermission(invoke: Invoke) {
        if (Build.VERSION.SDK_INT < 33 || getPermissionState("notifications") == PermissionState.GRANTED) {
            answer(invoke)
            return
        }
        requestPermissionForAlias("notifications", invoke, "notificationsAnswered")
    }

    @PermissionCallback
    private fun notificationsAnswered(invoke: Invoke) {
        answer(invoke)
    }

    private fun answer(invoke: Invoke) {
        val result = JSObject()
        result.put("granted", NotificationManagerCompat.from(activity).areNotificationsEnabled())
        invoke.resolve(result)
    }

    @Command
    fun openUrl(invoke: Invoke) {
        val args = invoke.parseArgs(UrlArgs::class.java)
        try {
            activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(args.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            invoke.resolve()
        } catch (error: Exception) {
            invoke.reject("No browser: ${error.message}")
        }
    }

    /** This install's Firebase token, or none (no Firebase settings in this build, no Google Play services). */
    @Command
    fun pushToken(invoke: Invoke) {
        val result = JSObject()
        result.put("platform", "android")
        val stored = AccountWatch.prefs(activity).getString(AccountWatch.PUSH_TOKEN, null)
        try {
            if (FirebaseApp.getApps(activity).isEmpty()) {
                result.put("token", stored)
                invoke.resolve(result)
                return
            }
            AccountWatch.channel(activity)
            FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
                val token = if (task.isSuccessful) task.result else stored
                if (task.isSuccessful && task.result != null) {
                    AccountWatch.prefs(activity).edit().putString(AccountWatch.PUSH_TOKEN, task.result).apply()
                }
                result.put("token", token)
                invoke.resolve(result)
            }
        } catch (error: Exception) {
            result.put("token", stored)
            invoke.resolve(result)
        }
    }
}
