package com.langame.lunet

import android.annotation.TargetApi
import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log
import java.nio.charset.CharacterCodingException
import java.util.UUID
import java.util.concurrent.Executor

internal enum class ArcadeOccupancy { OPEN, PREPARING, PLAYING }

internal data class ArcadeLanRoom(
    val id: String,
    val gameId: String,
    val title: String,
    val address: String,
    val board: String? = null,
    val occupancy: ArcadeOccupancy = ArcadeOccupancy.OPEN,
) {
    val open get() = occupancy == ArcadeOccupancy.OPEN
}

/** Untrusted hints only. The invitation and native handshake still control admission. */
internal object ArcadeLanRecord {
    const val TYPE = "_lunet-arcade._tcp"
    const val PORT = 37623
    private val name = Regex("Lunet-(1|2-ready|2-play)-([0-9a-f]{16})")
    private val digest = Regex("[0-9a-f]{64}")
    private val controls = Regex("[\\p{Cc}\\p{Cf}\\p{Zl}\\p{Zp}]")

    fun newId() = "Lunet-1-" + UUID.randomUUID().toString().replace("-", "").take(16)
    fun validId(id: String?) = id != null && name.matches(id)

    // Old clients treat any v1 advertisement as joinable. Change the instance name
    // on occupancy changes so pre-34 Android also resolves the new service.
    fun serviceName(id: String, occupancy: ArcadeOccupancy) = when (occupancy) {
        ArcadeOccupancy.OPEN -> id
        ArcadeOccupancy.PREPARING -> "Lunet-2-ready-" + id.removePrefix("Lunet-1-")
        ArcadeOccupancy.PLAYING -> "Lunet-2-play-" + id.removePrefix("Lunet-1-")
    }

    // Keep even four-byte Unicode titles below the 255-byte DNS-SD TXT field limit.
    fun title(value: String): String {
        val clean = controls.replace(value, " ").trim()
        val count = clean.codePointCount(0, clean.length).coerceAtMost(48)
        return clean.take(clean.offsetByCodePoints(0, count)).trimEnd()
    }

    fun fields(game: ArcadeGame, address: String): Map<String, String>? {
        val label = title(game.title)
        if (!game.supportsLan || !digest.matches(game.id) || label.isBlank() || !ArcadeLan.validAddress(address)) return null
        val board = game.board.takeIf { it.isNotBlank() && title(it) == it } ?: return null
        return mapOf("game" to game.id, "title" to label, "ip" to address, "board" to board)
    }

    fun read(id: String, port: Int, attributes: Map<String, ByteArray>, hosts: List<String>): ArcadeLanRoom? {
        if (port != PORT) return null
        val (version, key) = name.matchEntire(id)?.destructured ?: return null
        val occupancy = when (version) {
            "1" -> ArcadeOccupancy.OPEN
            "2-ready" -> ArcadeOccupancy.PREPARING
            "2-play" -> ArcadeOccupancy.PLAYING
            else -> return null
        }
        fun field(key: String): String? = try {
            attributes[key]?.decodeToString(throwOnInvalidSequence = true)
        } catch (_: CharacterCodingException) {
            null
        }
        val game = field("game")?.takeIf { digest.matches(it) } ?: return null
        val label = field("title")?.takeIf { it.isNotBlank() && title(it) == it } ?: return null
        // Never follow a TXT redirect to another host or a DNS name.
        val ip = field("ip")?.takeIf { it in hosts && ArcadeLan.validAddress(it) } ?: return null
        val board = if ("board" !in attributes && occupancy == ArcadeOccupancy.OPEN) null else {
            field("board")?.takeIf { it.isNotBlank() && title(it) == it } ?: return null
        }
        return ArcadeLanRoom("Lunet-1-$key", game, label, ip, board, occupancy)
    }

    // An old instance may linger briefly while its replacement is already visible.
    // Never offer its free seat while a full announcement exists for that cabinet.
    fun cabinets(rooms: List<ArcadeLanRoom>) = rooms.groupBy { it.id }.values.map { views ->
        views.maxBy { it.occupancy }
    }
}

/** Call and close on the main thread. Android may deliver late callbacks on its NSD thread. */
internal object ArcadeLanDiscovery {
    fun browse(context: Context, update: (List<ArcadeLanRoom>) -> Unit, unavailable: () -> Unit): AutoCloseable {
        val session = Session(context, unavailable)
        session.begin { manager ->
            val browser = Browser(manager, session, update)
            manager.discoverServices(ArcadeLanRecord.TYPE, NsdManager.PROTOCOL_DNS_SD, browser)
            browser
        }
        return session
    }

    fun publish(
        context: Context, game: ArcadeGame, address: String, roomId: String,
        occupancy: ArcadeOccupancy, unavailable: () -> Unit,
    ): AutoCloseable {
        val session = Session(context, unavailable)
        session.begin { manager ->
            val fields = ArcadeLanRecord.fields(game, address) ?: return@begin null
            val info = NsdServiceInfo().apply {
                serviceType = ArcadeLanRecord.TYPE
                serviceName = ArcadeLanRecord.serviceName(roomId, occupancy)
                port = ArcadeLanRecord.PORT
                fields.forEach { (key, value) -> setAttribute(key, value) }
            }
            val listener = object : NsdManager.RegistrationListener {
                override fun onRegistrationFailed(info: NsdServiceInfo, error: Int) = session.failed()
                override fun onServiceRegistered(info: NsdServiceInfo) = Unit
                override fun onServiceUnregistered(info: NsdServiceInfo) = Unit
                override fun onUnregistrationFailed(info: NsdServiceInfo, error: Int) {
                    Log.w("Arcade", "Could not withdraw LAN advertisement ($error)")
                }
            }
            manager.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener)
            AutoCloseable { manager.unregisterService(listener) }
        }
        return session
    }

    private class Session(context: Context, private val unavailable: () -> Unit) : AutoCloseable {
        val main: Executor = context.applicationContext.mainExecutor
        private val manager = context.applicationContext.getSystemService(NsdManager::class.java)
        private var resource: AutoCloseable? = null
        private var closed = false

        fun begin(start: (NsdManager) -> AutoCloseable?) {
            resource = try {
                manager?.let(start)
            } catch (_: RuntimeException) {
                // Permission changes, system service failures and unsupported NSD implementations.
                null
            }
            if (resource == null) failed()
        }

        fun dispatch(action: () -> Unit) = main.execute { if (!closed) action() }

        fun failed() = dispatch {
            close()
            unavailable()
        }

        override fun close() {
            if (closed) return
            closed = true
            resource?.let(::release)
            resource = null
        }
    }

    private fun release(resource: AutoCloseable) {
        try {
            resource.close()
        } catch (error: RuntimeException) {
            // Android can already have dropped a failed registration before our close arrives.
            Log.w("Arcade", "Could not stop LAN discovery: ${error.javaClass.simpleName}")
        }
    }

    private class Service(val info: NsdServiceInfo) {
        var subscription: AutoCloseable? = null
        var requested = false
        var room: ArcadeLanRoom? = null
    }

    private class Browser(
        private val manager: NsdManager,
        private val session: Session,
        private val update: (List<ArcadeLanRoom>) -> Unit,
    ) : NsdManager.DiscoveryListener, AutoCloseable {
        private val services = linkedMapOf<String, Service>()
        private var resolving = false

        override fun onDiscoveryStarted(type: String) = Unit
        override fun onDiscoveryStopped(type: String) = Unit
        override fun onStartDiscoveryFailed(type: String, error: Int) = session.failed()
        override fun onStopDiscoveryFailed(type: String, error: Int) {
            Log.w("Arcade", "Could not stop LAN browser ($error)")
        }

        override fun onServiceFound(info: NsdServiceInfo) = session.dispatch {
            val id = info.serviceName ?: return@dispatch
            // Bound the platform's listener slots, including records with bogus TXT data.
            if (!ArcadeLanRecord.validId(id) || id in services || services.size >= 8) return@dispatch
            val service = Service(info)
            services[id] = service
            try {
                if (Build.VERSION.SDK_INT >= 34) watch(service) else nextLegacy()
            } catch (_: RuntimeException) {
                session.failed()
            }
        }

        override fun onServiceLost(info: NsdServiceInfo) = session.dispatch {
            val service = services.remove(info.serviceName) ?: return@dispatch
            service.subscription?.let(::release)
            if (service.room != null) notifyRooms()
        }

        private fun notifyRooms() = update(ArcadeLanRecord.cabinets(services.values.mapNotNull { it.room }))

        @Suppress("DEPRECATION")
        private fun resolved(service: Service, info: NsdServiceInfo?) {
            val id = service.info.serviceName
            if (services[id] !== service) return
            val room = if (info == null || info.serviceName != id) null else {
                val hosts = if (Build.VERSION.SDK_INT >= 34) info.hostAddresses.mapNotNull { it.hostAddress }
                else listOfNotNull(info.host?.hostAddress)
                ArcadeLanRecord.read(id, info.port, info.attributes, hosts)
            }
            if (room != service.room) {
                service.room = room
                notifyRooms()
            }
        }

        @TargetApi(34)
        private fun watch(service: Service) {
            val listener = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(error: Int) = session.failed()
                override fun onServiceInfoCallbackUnregistered() = Unit
                override fun onServiceLost() = session.dispatch { resolved(service, null) }
                override fun onServiceUpdated(info: NsdServiceInfo) = session.dispatch { resolved(service, info) }
            }
            manager.registerServiceInfoCallback(service.info, session.main, listener)
            service.subscription = AutoCloseable { manager.unregisterServiceInfoCallback(listener) }
        }

        // Older Android releases accept only one outstanding resolve. A lost service's
        // late result must not resurrect it, even if a new instance has the same name.
        @Suppress("DEPRECATION")
        private fun nextLegacy() {
            if (resolving) return
            val service = services.values.firstOrNull { !it.requested } ?: return
            service.requested = true
            resolving = true
            val listener = object : NsdManager.ResolveListener {
                override fun onResolveFailed(info: NsdServiceInfo, error: Int) = completed(null)
                override fun onServiceResolved(info: NsdServiceInfo) = completed(info)
                private fun completed(info: NsdServiceInfo?) = session.dispatch {
                    resolving = false
                    resolved(service, info)
                    try {
                        nextLegacy()
                    } catch (_: RuntimeException) {
                        session.failed()
                    }
                }
            }
            manager.resolveService(service.info, listener)
        }

        override fun close() {
            services.values.forEach { it.subscription?.let(::release) }
            services.clear()
            manager.stopServiceDiscovery(this)
        }
    }
}
