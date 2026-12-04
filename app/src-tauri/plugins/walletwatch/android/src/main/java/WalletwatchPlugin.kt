// "Check wallet connections" on Android: the watched wallets (addresses and
// their last seen state; never a key) are kept in the app's private
// preferences, a WorkManager job reads each wallet's code every 15 minutes
// (network required), and a wallet that was delegated to one of the reviewed
// Diamonds and no longer is gets one local notification. Tapping it opens the
// website's dashboard. The app reads and writes the same list from Rust.
package com.sivilization.anubisauto.walletwatch

import android.Manifest
import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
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
}

@InvokeArg
class UrlArgs {
    var url: String = ""
}

/** The list, the configuration and the check, shared by the plugin and the worker. */
object WalletWatch {
    private const val PREFS = "anubisauto-signer-walletwatch"
    const val LIST = "list"
    const val RPC = "rpc"
    const val OURS = "ours"
    const val DASHBOARD = "dashboard"
    const val AGENT = "agent"
    const val TITLE = "title"
    const val BODY = "body"
    private const val WORK = "anubisauto-signer-walletwatch"
    private const val CHANNEL = "walletwatch"
    private const val DEFAULT_TITLE = "Anubis Automation stopped"
    private const val DEFAULT_BODY = "Another platform changed the connection of account {address}. Tap here to reconnect it."
    private const val DEFAULT_DASHBOARD = "https://anubis.sivilization.com/dashboard"

    fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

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
            val request = PeriodicWorkRequest.Builder(WalletWatchWorker::class.java, 15, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            manager.enqueueUniquePeriodicWork(WORK, ExistingPeriodicWorkPolicy.KEEP, request)
        } else {
            manager.cancelUniqueWork(WORK)
        }
    }

    /**
     * Read each watched wallet's code. A wallet that was "ours" (delegated to
     * a reviewed Diamond) and no longer is becomes "lost": one notification
     * per change, never one per check. A wallet that cannot be read keeps its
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
        val entries = before.optJSONArray("entries") ?: JSONArray()
        for (index in 0 until entries.length()) {
            val address = entries.optJSONObject(index)?.optString("address") ?: continue
            val code = try { code(rpc, agent, address) } catch (error: Exception) { null } ?: continue
            val target = if (code.startsWith("0xef0100") && code.length == 48) "0x" + code.substring(8) else ""
            seen[address.lowercase()] = Pair(if (ours.contains(code)) "ours" else "lost", if (ours.contains(code)) "" else target)
        }
        // The app may have changed the list meanwhile: apply the readings to the list as it is now.
        val now = parse(prefs.getString(LIST, null))
        val current = now.optJSONArray("entries") ?: JSONArray()
        val lost = mutableListOf<String>()
        for (index in 0 until current.length()) {
            val entry = current.optJSONObject(index) ?: continue
            val address = entry.optString("address")
            val (state, target) = seen[address.lowercase()] ?: continue
            if (state == "lost" && entry.optString("state") == "ours") lost.add(address)
            entry.put("state", state)
            entry.put("target", target)
            entry.put("checked", System.currentTimeMillis() / 1000)
        }
        prefs.edit().putString(LIST, now.toString()).commit()
        for (address in lost) notify(context, address)
    }

    private fun code(rpc: String, agent: String, address: String): String {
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
                .put("method", "eth_getCode")
                .put("params", JSONArray().put(address).put("latest"))
            connection.outputStream.use { it.write(body.toString().toByteArray(Charsets.UTF_8)) }
            if (connection.responseCode != 200) throw IOException("HTTP ${connection.responseCode}")
            val answer = JSONObject(connection.inputStream.bufferedReader().use { it.readText() })
            if (answer.has("error") || !answer.has("result")) throw IOException("RPC error")
            return answer.getString("result").lowercase()
        } finally {
            connection.disconnect()
        }
    }

    /** One local notification for a wallet another platform took; tapping it opens the dashboard. */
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
        if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel(CHANNEL, title, NotificationManager.IMPORTANCE_HIGH)
            context.getSystemService(NotificationManager::class.java)?.createNotificationChannel(channel)
        }
        val open = Intent(Intent.ACTION_VIEW, Uri.parse(prefs.getString(DASHBOARD, null) ?: DEFAULT_DASHBOARD))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val tap = PendingIntent.getActivity(
            context, address.lowercase().hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_walletwatch)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(address.lowercase().hashCode(), notification)
        } catch (error: SecurityException) {
            // Notifications are not allowed: the app shows the notice when it opens.
        }
    }
}

/** The periodic background check (WorkManager runs it off the main thread). */
class WalletWatchWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        WalletWatch.check(applicationContext)
        return Result.success()
    }
}

@TauriPlugin(permissions = [Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")])
class WalletwatchPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun configure(invoke: Invoke) {
        val args = invoke.parseArgs(ConfigureArgs::class.java)
        WalletWatch.prefs(activity).edit()
            .putString(WalletWatch.RPC, args.rpc)
            .putString(WalletWatch.OURS, args.ours.joinToString(",") { it.lowercase() })
            .putString(WalletWatch.DASHBOARD, args.dashboard)
            .putString(WalletWatch.AGENT, args.agent)
            .commit()
        WalletWatch.schedule(activity)
        invoke.resolve()
    }

    @Command
    fun load(invoke: Invoke) {
        val result = JSObject()
        result.put("json", WalletWatch.prefs(activity).getString(WalletWatch.LIST, "") ?: "")
        invoke.resolve(result)
    }

    @Command
    fun save(invoke: Invoke) {
        val args = invoke.parseArgs(SaveArgs::class.java)
        WalletWatch.prefs(activity).edit().putString(WalletWatch.LIST, args.json).commit()
        WalletWatch.schedule(activity)
        invoke.resolve()
    }

    @Command
    fun setTexts(invoke: Invoke) {
        val args = invoke.parseArgs(TextsArgs::class.java)
        WalletWatch.prefs(activity).edit().putString(WalletWatch.TITLE, args.title).putString(WalletWatch.BODY, args.body).commit()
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
}
