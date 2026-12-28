package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import java.io.File
import java.net.URL
import java.util.concurrent.Executors
import javax.net.ssl.HttpsURLConnection
import org.json.JSONObject

/** Public catalog art only. Account, library and launch state never come from this query. */
internal object EpicArtwork {
    private val itemId = Regex("[0-9a-fA-F]{32}")
    private const val CDN = "https://cdn1.epicgames.com/"
    private const val REGION = "https://cdn1-epicgames-1251447533.file.myqcloud.com"
    private const val MAX_RESPONSE = 256 * 1024
    private const val QUERY = "query LunetArtwork(\$namespace: String!, \$id: String!) { Catalog { " +
        "catalogItem(namespace: \$namespace, id: \$id, locale: \"en-US\") { " +
        "id namespace keyImages { type url } releaseInfo { appId } } " +
        "searchStore(namespace: \$namespace, count: 24, locale: \"en-US\") { elements { " +
        "namespace offerType items { id namespace } keyImages { type url } } } } }"

    /** Epic routes some regions to its COS bucket. Only the exact same path can move there. */
    fun regionalImage(url: String, location: String?): String? {
        if (!url.startsWith(CDN) || !EpicCatalog.validCover(url)) return null
        val path = url.removePrefix(CDN)
        return "$REGION/$path".takeIf { location == it || location == "$REGION:443/$path" }
    }

    fun select(product: EpicProduct, json: String): String? {
        val root = MiniJson.parse(json, strict = true) as? Map<*, *> ?: return null
        val data = root["data"] as? Map<*, *> ?: return null
        val catalog = data["Catalog"] as? Map<*, *> ?: return null
        fun matches(item: Map<*, *>) =
            item["namespace"] == product.namespace && item["id"] == product.catalogId

        val item = catalog["catalogItem"] as? Map<*, *>
        if (item != null) {
            if (!matches(item)) return null
            val releases = item["releaseInfo"] as? List<*>
            if (!releases.isNullOrEmpty() && releases.none { (it as? Map<*, *>)?.get("appId") == product.appName }) return null
            EpicCatalog.image(item)?.let { return it }
        }
        // Some store items contain only ratings. Use a single-game offer for that exact item.
        val search = catalog["searchStore"] as? Map<*, *> ?: return null
        val offers = search["elements"] as? List<*> ?: return null
        for (offer in offers) {
            if (offer !is Map<*, *> || offer["namespace"] != product.namespace || offer["offerType"] != "BASE_GAME") continue
            val game = (offer["items"] as? List<*>)?.singleOrNull() as? Map<*, *> ?: continue
            if (matches(game)) EpicCatalog.image(offer)?.let { return it }
        }
        return null
    }

    fun lookup(product: EpicProduct): String? {
        if (!itemId.matches(product.catalogId)) return null
        val body = JSONObject().put("query", QUERY).put("variables", JSONObject()
            .put("namespace", product.namespace).put("id", product.catalogId)).toString().encodeToByteArray()
        val connection = URL("https://store.epicgames.com/graphql").openConnection() as HttpsURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 4_000
            connection.readTimeout = 6_000
            connection.requestMethod = "POST"
            connection.doOutput = true
            connection.setFixedLengthStreamingMode(body.size)
            connection.setRequestProperty("Content-Type", "application/json")
            connection.setRequestProperty("Accept", "application/json")
            connection.outputStream.use { it.write(body) }
            if (connection.responseCode != 200 || connection.contentLengthLong > MAX_RESPONSE) return null
            val bytes = ByteArray(MAX_RESPONSE + 1)
            var size = 0
            connection.inputStream.use { input ->
                while (size <= MAX_RESPONSE) {
                    val n = input.read(bytes, size, bytes.size - size)
                    if (n == -1) break
                    size += n
                }
            }
            return if (size <= MAX_RESPONSE) select(product, bytes.decodeToString(0, size)) else null
        } finally {
            connection.disconnect()
        }
    }
}

internal class EpicCovers(context: Context) {
    private data class Request(val product: EpicProduct, val url: String?)

    private val cache = RemoteCoverCache(File(context.cacheDir, "epic-art"), EpicArtwork::regionalImage)
    private val io = Executors.newFixedThreadPool(3)
    private val requests = CoverLoadQueue<Request, Bitmap>(io, context.mainExecutor, false, ::fetch, 3) { _, _ -> }
    private var closed = false

    fun load(product: EpicProduct, url: String?, done: (Bitmap?) -> Unit) {
        if (!closed) requests.load(Request(product, url), done)
    }

    fun cancel() = requests.cancel()

    fun shutdown() {
        closed = true
        cancel()
        io.shutdownNow()
    }

    private fun fetch(request: Request): Bitmap? {
        val product = request.product
        val url = request.url?.takeIf(EpicCatalog::validCover)
        val key = url ?: "${product.namespace}:${product.catalogId}:${product.appName}"
        return cache.load(key) {
            sequence {
                if (url != null) yield(url)
                EpicArtwork.lookup(product)?.let { yield(it) }
            }
        }
    }
}
