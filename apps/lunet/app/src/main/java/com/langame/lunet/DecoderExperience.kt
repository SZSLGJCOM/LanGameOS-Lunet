package com.langame.lunet

internal data class DecoderExperience(
    val key: String,
    val recordedAtMillis: Long,
    val failure: DecoderFailureClass?,
    val diagnostic: String,
    val observations: Int = 1,
)

/** Runtime+target keys are supplied by the platform store. Observations influence
 * ordering only; they never manufacture a capability or permanently ban a driver. */
internal class DecoderExperienceHistory(initial: List<DecoderExperience> = emptyList()) {
    private val records = linkedMapOf<String, DecoderExperience>()
    init { initial.takeLast(MAX_RECORDS).forEach { records[it.key] = it } }

    fun observe(value: DecoderExperience) {
        val previous = records[value.key]
        val preserveFailure = value.failure in setOf(DecoderFailureClass.TRANSIENT, DecoderFailureClass.RECLAIMED) &&
            previous?.failure in setOf(DecoderFailureClass.RECOVERABLE, DecoderFailureClass.FATAL, DecoderFailureClass.NO_OUTPUT)
        val current = if (preserveFailure) requireNotNull(previous) else value
        records.remove(value.key)
        records[value.key] = current.copy(diagnostic = current.diagnostic.filterNot(Char::isISOControl).take(160),
            observations = ((previous?.observations ?: 0) + 1).coerceAtMost(1_000_000))
        while (records.size > MAX_RECORDS) records.remove(records.keys.first())
    }

    fun penalty(key: String, nowMillis: Long): Int {
        val record = records[key] ?: return 0
        if (nowMillis < record.recordedAtMillis || nowMillis - record.recordedAtMillis > MAX_AGE_MILLIS) return 0
        return when (record.failure) {
            DecoderFailureClass.FATAL, DecoderFailureClass.NO_OUTPUT -> 2
            DecoderFailureClass.RECOVERABLE -> 1
            // Resource contention/reclamation is not evidence of a defective decoder.
            else -> 0
        }
    }

    /** An unexpired defect record; contention, reclamation and confirmed output do not reject. */
    fun rejected(key: String, nowMillis: Long): Boolean = penalty(key, nowMillis) > 0

    fun snapshot(): List<DecoderExperience> = records.values.toList()
    companion object {
        const val MAX_RECORDS = 64
        const val MAX_AGE_MILLIS = 7 * 24 * 60 * 60 * 1_000L
    }
}
