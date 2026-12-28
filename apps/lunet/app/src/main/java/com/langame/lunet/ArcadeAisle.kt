package com.langame.lunet

internal data class ArcadeStation(val game: ArcadeGame?, val room: ArcadeLanRoom? = null) {
    val key: String = room?.let { "room:${it.id}" } ?: requireNotNull(game).id
    val canSit get() = room?.open != false
}

/** Keep every manual choice available. An advertised board and title are hints, never proof. */
internal fun ArcadeLanRoom.candidates(games: List<ArcadeGame>): List<ArcadeGame> =
    games.sortedBy { game ->
        val sameBoard = game.board == board
        val sameTitle = ArcadeLanRecord.title(game.title).equals(title, ignoreCase = true)
        when {
            game.id == gameId -> 0
            sameBoard && sameTitle -> 1
            sameBoard -> 2
            sameTitle -> 3
            else -> 4
        }
    }

/** One lap of the hall. Selecting a cabinet moves the cursor, never the other cabinets. */
internal class ArcadeAisle(games: List<ArcadeGame>, initial: ArcadeGame) {
    private val library = games.associateBy { it.id }
    var local: ArcadeGame = requireNotNull(library[initial.id])
        private set
    var stations: List<ArcadeStation> = library.values.map { ArcadeStation(it) }
        private set
    var index: Int = stations.indexOfFirst { it.key == local.id }
        private set
    val current: ArcadeStation get() = stations[index]

    fun canJoin(room: ArcadeLanRoom) = room.open && stations.any { it.room == room }

    fun select(key: String): Boolean {
        val position = stations.indexOfFirst { it.key == key }
        if (position < 0) return false
        index = position
        if (current.room == null) local = checkNotNull(current.game)
        return true
    }

    private fun station(room: ArcadeLanRoom) = ArcadeStation(library[room.gameId], room)

    fun discover(rooms: List<ArcadeLanRoom>) {
        val selected = current
        val arrivals = rooms.associateByTo(linkedMapOf()) { it.id }
        val next = stations.mapNotNullTo(mutableListOf()) { previous ->
            val room = previous.room ?: return@mapNotNullTo previous
            arrivals.remove(room.id)?.let(::station)
        }
        // A familiar service name must not silently redirect a pending seat choice.
        val retained = next.indexOfFirst {
            it.key == selected.key && it.room?.address == selected.room?.address && it.room?.gameId == selected.room?.gameId
        }
        index = if (retained >= 0) retained else next.indexOfFirst { it.key == local.id }
        next.addAll(index + 1, arrivals.values.map(::station))
        stations = next
    }
}
