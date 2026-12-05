package io.kuroha.bridge

import eu.kanade.tachiyomi.source.model.Filter
import eu.kanade.tachiyomi.source.model.FilterList
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlin.reflect.KClass

private data class FilterCodec(
    val typeTag: String,
    val encode: JsonObjectBuilder.(Filter<*>) -> Unit,
    val decode: (Filter<*>, JsonObject) -> Unit = { _, _ -> },
)

private val FILTER_CODECS: Map<KClass<out Filter<*>>, FilterCodec> = mapOf(
    Filter.Header::class to FilterCodec(
        typeTag = "header",
        encode = {},
    ),
    Filter.Separator::class to FilterCodec(
        typeTag = "separator",
        encode = {},
    ),
    Filter.Text::class to FilterCodec(
        typeTag = "text",
        encode = { f -> put("state", (f as Filter.Text).state) },
        decode = { f, obj ->
            obj["state"]?.jsonPrimitive?.contentOrNull?.let { (f as Filter.Text).state = it }
        },
    ),
    Filter.CheckBox::class to FilterCodec(
        typeTag = "checkbox",
        encode = { f -> put("state", (f as Filter.CheckBox).state) },
        decode = { f, obj ->
            obj["state"]?.jsonPrimitive?.booleanOrNull?.let { (f as Filter.CheckBox).state = it }
        },
    ),
    Filter.TriState::class to FilterCodec(
        typeTag = "tristate",
        encode = { f -> put("state", (f as Filter.TriState).state) },
        decode = { f, obj ->
            obj["state"]?.jsonPrimitive?.intOrNull?.let { (f as Filter.TriState).state = it.coerceIn(0, 2) }
        },
    ),
    Filter.Select::class to FilterCodec(
        typeTag = "select",
        encode = { f ->
            val sel = f as Filter.Select<*>
            put("values", JsonArray(sel.values.map { JsonPrimitive(it.toString()) }))
            put("state", sel.state)
        },
        decode = { f, obj ->
            val sel = f as Filter.Select<*>
            obj["state"]?.jsonPrimitive?.intOrNull?.let { idx ->
                sel.state = idx.coerceIn(0, (sel.values.size - 1).coerceAtLeast(0))
            }
        },
    ),
    Filter.Group::class to FilterCodec(
        typeTag = "group",
        encode = { f ->
            val grp = f as Filter.Group<*>
            val nested = grp.state.mapNotNull { child -> (child as? Filter<*>)?.let(::encodeFilter) }
            put("filters", JsonArray(nested))
        },
        decode = { f, obj ->
            val grp = f as Filter.Group<*>
            val nested = obj["filters"]?.jsonArray ?: return@FilterCodec
            grp.state.zip(nested).forEach { (child, node) ->
                (child as? Filter<*>)?.let { decodeFilter(it, node.jsonObject) }
            }
        },
    ),
    Filter.Sort::class to FilterCodec(
        typeTag = "sort",
        encode = { f ->
            val sort = f as Filter.Sort
            put("values", JsonArray(sort.values.map(::JsonPrimitive)))
            val payload = sort.state?.let { sel ->
                buildJsonObject {
                    put("index", sel.index)
                    put("ascending", sel.ascending)
                }
            } ?: JsonNull
            put("state", payload)
        },
        decode = { f, obj ->
            val sort = f as Filter.Sort
            val selObj = obj["state"] as? JsonObject ?: run {
                sort.state = null
                return@FilterCodec
            }
            val rawIdx = selObj["index"]?.jsonPrimitive?.intOrNull ?: return@FilterCodec
            val bounded = rawIdx.coerceIn(0, (sort.values.size - 1).coerceAtLeast(0))
            val asc = selObj["ascending"]?.jsonPrimitive?.booleanOrNull ?: true
            sort.state = Filter.Sort.Selection(bounded, asc)
        },
    ),
)

private fun resolveCodec(filter: Filter<*>): FilterCodec? =
    FILTER_CODECS[filter::class] ?: FILTER_CODECS.entries.firstOrNull { (k, _) -> k.isInstance(filter) }?.value

private fun encodeFilter(filter: Filter<*>): JsonObject = buildJsonObject {
    put("name", filter.name)
    resolveCodec(filter)?.let { codec ->
        put("type", codec.typeTag)
        codec.encode(this, filter)
    }
}

private fun decodeFilter(filter: Filter<*>, payload: JsonObject) {
    resolveCodec(filter)?.decode?.invoke(filter, payload)
}

fun FilterList.toJson(): JsonArray = JsonArray(map(::encodeFilter))

fun FilterList.applyJson(states: JsonArray) {
    zip(states).forEach { (filter, node) ->
        (node as? JsonObject)?.let { decodeFilter(filter, it) }
    }
}
