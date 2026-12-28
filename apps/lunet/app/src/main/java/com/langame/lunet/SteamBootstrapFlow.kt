package com.langame.lunet

import android.app.Activity
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import java.io.File
import java.lang.ref.WeakReference

internal enum class SteamSetupStepState { Pending, Active, Done, Failed }

internal data class SteamSetupUiModel(
    val eyebrow: String,
    val title: String,
    val subtitle: String,
    val actionLabel: String,
    val percentText: String,
    val progressPercent: Int?,
    val leftMeta: String,
    val rightMeta: String,
    val stepStates: List<SteamSetupStepState>,
    val errorDetail: String?,
    val retryLabel: String,
    val isFailed: Boolean,
    val isCompleted: Boolean,
) {
    companion object {
        fun fromProgress(p: SteamBootstrap.Progress): SteamSetupUiModel {
            val retrying = p.retryWaitSec > 0
            val pct = if (p.phase == SteamBootstrap.Phase.Download && p.total > 0L) {
                (p.bytes * 100L / p.total).toInt().coerceIn(0, 100)
            } else {
                null
            }
            val actionLabel = when {
                retrying -> uiText(R.string.steam_attempt, p.attempt, p.maxAttempts)
                p.phase == SteamBootstrap.Phase.Manifest -> uiText(R.string.steam_connecting)
                p.phase == SteamBootstrap.Phase.Download ->
                    if (p.bytes > 0L && p.bytesPerSecond == 0L && p.attempt > 1) uiText(R.string.steam_resuming)
                    else uiText(R.string.steam_progress)
                p.phase == SteamBootstrap.Phase.Verify -> uiText(R.string.steam_verifying)
                else -> uiText(R.string.steam_installing)
            }
            val leftMeta = if (pct != null) "${StoragePolicy.size(p.bytes)} / ${StoragePolicy.size(p.total)}" else ""
            val rightMeta = if (pct != null && !retrying) {
                val speed = SteamBootstrap.formatSpeed(p.bytesPerSecond)
                val eta = SteamBootstrap.formatEta((p.total - p.bytes).coerceAtLeast(0L), p.bytesPerSecond)
                listOf(speed, eta).filter { it.isNotEmpty() }.joinToString("  ·  ")
            } else {
                ""
            }
            val steps = when (p.phase) {
                SteamBootstrap.Phase.Manifest -> listOf(
                    SteamSetupStepState.Active,
                    SteamSetupStepState.Pending,
                    SteamSetupStepState.Pending,
                    SteamSetupStepState.Pending,
                )
                SteamBootstrap.Phase.Download -> listOf(
                    SteamSetupStepState.Done,
                    SteamSetupStepState.Active,
                    SteamSetupStepState.Pending,
                    SteamSetupStepState.Pending,
                )
                SteamBootstrap.Phase.Verify, SteamBootstrap.Phase.Install -> listOf(
                    SteamSetupStepState.Done,
                    SteamSetupStepState.Done,
                    SteamSetupStepState.Active,
                    SteamSetupStepState.Pending,
                )
            }
            return SteamSetupUiModel(
                eyebrow = if (retrying) uiQuantity(R.plurals.steam_auto_retry, p.retryWaitSec, p.retryWaitSec) else "",
                title = uiText(R.string.steam_first_launch),
                subtitle = uiText(R.string.steam_setup_scope),
                actionLabel = actionLabel,
                percentText = pct?.let { "$it%" } ?: "",
                progressPercent = pct,
                leftMeta = leftMeta,
                rightMeta = rightMeta,
                stepStates = steps,
                errorDetail = null,
                retryLabel = uiText(R.string.action_retry),
                isFailed = false,
                isCompleted = false,
            )
        }

        fun completed(totalBytes: Long = 0L): SteamSetupUiModel = SteamSetupUiModel(
            eyebrow = "",
            title = uiText(R.string.steam_entering),
            subtitle = if (totalBytes > 0L) uiText(R.string.steam_downloaded, StoragePolicy.size(totalBytes)) else "",
            actionLabel = uiText(R.string.steam_launcher_installed),
            percentText = "100%",
            progressPercent = 100,
            leftMeta = "",
            rightMeta = "",
            stepStates = listOf(
                SteamSetupStepState.Done,
                SteamSetupStepState.Done,
                SteamSetupStepState.Done,
                SteamSetupStepState.Active,
            ),
            errorDetail = null,
            retryLabel = uiText(R.string.action_retry),
            isFailed = false,
            isCompleted = true,
        )

        fun failed(
            phase: SteamBootstrap.Phase,
            detail: String,
            retainedBytes: Long,
            totalBytes: Long = 0L,
        ): SteamSetupUiModel {
            val failedIdx = when (phase) {
                SteamBootstrap.Phase.Manifest -> 0
                SteamBootstrap.Phase.Download -> 1
                SteamBootstrap.Phase.Verify, SteamBootstrap.Phase.Install -> 2
            }
            val steps = List(4) { idx ->
                when {
                    idx < failedIdx -> SteamSetupStepState.Done
                    idx == failedIdx -> SteamSetupStepState.Failed
                    else -> SteamSetupStepState.Pending
                }
            }
            val retryLabel = if (retainedBytes >= 1024L * 1024L) uiText(R.string.steam_resume) else uiText(R.string.steam_try_again)
            val retained = when {
                retainedBytes >= 1024L * 1024L && totalBytes > 0L ->
                    uiText(R.string.steam_retained_progress, StoragePolicy.size(retainedBytes), StoragePolicy.size(totalBytes))
                retainedBytes >= 1024L * 1024L -> uiText(R.string.steam_retained, StoragePolicy.size(retainedBytes))
                else -> ""
            }
            return SteamSetupUiModel(
                eyebrow = "",
                title = uiText(R.string.steam_setup_failed),
                subtitle = retained,
                actionLabel = "",
                percentText = "",
                progressPercent = null,
                leftMeta = "",
                rightMeta = "",
                stepStates = steps,
                errorDetail = detail,
                retryLabel = retryLabel,
                isFailed = true,
                isCompleted = false,
            )
        }
    }
}

/** The first Steam launch remains on this screen until setup finishes or the player cancels. */
internal class SteamSetupOverlay(
    private val activity: Activity,
    private val onRetry: () -> Unit,
    private val onCancel: () -> Unit,
) : FrameLayout(activity) {

    private class StepRow(val badge: TextView, val title: TextView)

    private val contentRow: LinearLayout
    private val heading: TextView
    private val subtitle: TextView

    private val progressBlock: LinearLayout
    private val actionLabel: TextView
    private val percentView: TextView
    private val bar: ProgressBar
    private val transfer: TextView
    private val errorText: TextView

    private val retryButton: Button
    private val cancelButton: ImageButton
    private val diagButton: ImageButton

    private val stepRows: List<StepRow>

    private var previous: SteamSetupUiModel? = null

    init {
        background = GradientDrawable(
            GradientDrawable.Orientation.TL_BR,
            intArrayOf(LunetStyle.background, LunetStyle.panel),
        )
        isClickable = true
        isFocusable = true

        heading = homeHeading(activity, "", 30f)
        subtitle = LunetStyle.text(activity, "", 14f, LunetStyle.secondary).apply {
            setLineSpacing(dp(3).toFloat(), 1f)
        }
        actionLabel = LunetStyle.text(activity, "", 15f, LunetStyle.foreground).apply {
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        }
        percentView = LunetStyle.text(activity, "", 18f, LunetStyle.foreground).apply {
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            fontFeatureSettings = "tnum"
        }
        bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            isIndeterminate = true
            progressDrawable = LunetStyle.progressDrawable(activity, trackColor = LunetStyle.border)
            indeterminateTintList = ColorStateList.valueOf(LunetStyle.accent)
        }
        transfer = LunetStyle.text(activity, "", 13f, LunetStyle.secondary).apply {
            breakStrategy = android.text.Layout.BREAK_STRATEGY_BALANCED
            fontFeatureSettings = "tnum"
        }
        progressBlock = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            addView(LinearLayout(activity).apply {
                gravity = Gravity.BOTTOM
                addView(actionLabel, LinearLayout.LayoutParams(0, -2, 1f))
                addView(percentView, LinearLayout.LayoutParams(-2, -2).apply { leftMargin = dp(12) })
            }, LinearLayout.LayoutParams(-1, -2))
            addView(bar, LinearLayout.LayoutParams(-1, dp(6)).apply { topMargin = dp(10) })
            addView(transfer, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(8) })
        }
        errorText = LunetStyle.text(activity, "", 15f, LunetStyle.warning).apply {
            setLineSpacing(dp(4).toFloat(), 1f)
            accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        }

        retryButton = LunetStyle.pageAction(LunetStyle.button(activity, "", onRetry), R.drawable.ic_rescan)
        cancelButton = LunetStyle.icon(activity, R.drawable.ic_close, HomeUiText.takeoverCancel, onCancel)
        diagButton = LunetStyle.icon(activity, R.drawable.ic_report, SessionMenuText.reportProblem) {
            DiagnosticScreen(activity).exportNow()
        }
        val config = resources.configuration
        val actions = activity.sessionActions(retryButton, cancelButton, diagButton)
        val leftColumn = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            addView(heading, LinearLayout.LayoutParams(-1, -2))
            addView(subtitle, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(8) })
            addView(progressBlock, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(20) })
            addView(errorText, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(12) })
            addView(actions, LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(14) })
        }

        val checklist = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            background = LunetStyle.shape(activity, LunetStyle.glass, radius = 18, stroke = LunetStyle.glassBorder)
            setPadding(dp(16), dp(10), dp(16), dp(10))
        }
        val steps = listOf(
            uiText(R.string.steam_connect), uiText(R.string.steam_get_launcher),
            uiText(R.string.steam_verify_install), uiText(R.string.steam_open_big_picture),
        )
        stepRows = steps.mapIndexed { index, label ->
            val badge = LunetStyle.text(activity, "", 12f).apply {
                gravity = Gravity.CENTER
                importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            }
            val title = LunetStyle.text(activity, label, 15f)
            checklist.addView(LinearLayout(activity).apply {
                gravity = Gravity.CENTER_VERTICAL
                minimumHeight = dp(42)
                addView(badge, LinearLayout.LayoutParams(dp(24), dp(24)).apply { marginEnd = dp(12) })
                addView(title, LinearLayout.LayoutParams(0, -2, 1f))
            })
            StepRow(badge, title)
        }

        val wide = config.screenWidthDp >= 520 * config.fontScale.coerceIn(1f, 1.2f)
        contentRow = LinearLayout(activity).apply {
            orientation = if (wide) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            if (wide) {
                addView(leftColumn, LinearLayout.LayoutParams(0, -2, 1.5f).apply { marginEnd = dp(28) })
                addView(checklist, LinearLayout.LayoutParams(0, -2, 1f))
            } else {
                addView(leftColumn, LinearLayout.LayoutParams(-1, -2))
                addView(checklist, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(16) })
            }
        }
        val container = ScrollView(activity).apply {
            isFillViewport = true
            isVerticalScrollBarEnabled = false
            clipToPadding = false
            addView(contentRow, LayoutParams(-1, -2))
        }
        addView(container, LayoutParams(-1, -1))
        applySafePadding(0, 0, 0, 0)
        setOnApplyWindowInsetsListener { _, insets ->
            val safe = if (Build.VERSION.SDK_INT >= 30) {
                insets.safeWindowInsets(includeIme = false)
            } else insets.cutoutInsets()
            applySafePadding(safe.left, safe.top, safe.right, safe.bottom)
            insets
        }
    }

    private fun applySafePadding(left: Int, top: Int, right: Int, bottom: Int) {
        val h = dp(if (resources.configuration.screenWidthDp < 620) 20 else 32)
        val v = dp(16)
        contentRow.setPadding(left + h, top + v, right + h, bottom + v)
    }

    fun playEntrance() {
        contentRow.animate().cancel()
        contentRow.alpha = 0f
        contentRow.translationY = dp(14).toFloat()
        contentRow.animate()
            .alpha(1f)
            .translationY(0f)
            .setDuration(HomeMotion.SLOW_MS)
            .setInterpolator(HomeMotion.EASE.interpolator())
            .start()
    }

    fun fadeOut(done: () -> Unit) {
        animate().cancel()
        animate()
            .alpha(0f)
            .setDuration(SessionTakeoverView.FADE_MS)
            .withEndAction(done)
            .start()
    }

    fun requestCancel() {
        onCancel()
    }

    fun render(model: SteamSetupUiModel) {
        heading.text = model.title
        subtitle.text = model.subtitle
        subtitle.visibility = if (model.subtitle.isEmpty()) GONE else VISIBLE
        progressBlock.visibility = if (model.isFailed) GONE else VISIBLE
        errorText.visibility = if (model.isFailed) VISIBLE else GONE
        retryButton.visibility = if (model.isFailed) VISIBLE else GONE
        diagButton.visibility = if (model.isFailed) VISIBLE else GONE
        cancelButton.visibility = if (model.isCompleted) GONE else VISIBLE
        if (model.isFailed != previous?.isFailed) {
            cancelButton.setImageResource(if (model.isFailed) R.drawable.ic_back else R.drawable.ic_close)
            cancelButton.contentDescription = if (model.isFailed) uiText(R.string.steam_back_home) else HomeUiText.takeoverCancel
            cancelButton.tooltipText = cancelButton.contentDescription
        }
        if (model.isFailed) {
            errorText.text = model.errorDetail
            retryButton.text = model.retryLabel
            if (previous?.isFailed != true) {
                retryButton.post { if (retryButton.isShown) retryButton.requestFocus() }
            }
        } else {
            actionLabel.text = if (model.eyebrow.isEmpty()) model.actionLabel else "${model.eyebrow} · ${model.actionLabel}"
            percentView.text = model.percentText
            percentView.visibility = if (model.percentText.isEmpty()) GONE else VISIBLE
            bar.isIndeterminate = model.progressPercent == null
            if (model.progressPercent != null) bar.progress = model.progressPercent
            if (model.isCompleted != (previous?.isCompleted == true)) {
                bar.progressDrawable = LunetStyle.progressDrawable(
                    activity,
                    fillColor = LunetStyle.accent,
                    trackColor = LunetStyle.border,
                )
            }
            transfer.text = when {
                model.rightMeta.isEmpty() -> model.leftMeta
                resources.configuration.screenWidthDp < 720 -> "${model.leftMeta}\n${model.rightMeta}"
                else -> "${model.leftMeta}  ·  ${model.rightMeta}"
            }
            transfer.visibility = if (transfer.text.isEmpty()) GONE else VISIBLE
        }
        stepRows.forEachIndexed { index, row ->
            val state = model.stepStates[index]
            if (previous?.stepStates?.get(index) == state) return@forEachIndexed
            val tint = when (state) {
                SteamSetupStepState.Done -> LunetStyle.secondary
                SteamSetupStepState.Active -> LunetStyle.accent
                SteamSetupStepState.Failed -> LunetStyle.warning
                SteamSetupStepState.Pending -> LunetStyle.border
            }
            row.badge.text = when (state) {
                SteamSetupStepState.Done -> "✓"
                SteamSetupStepState.Failed -> "!"
                else -> "${index + 1}"
            }
            row.badge.setTextColor(if (state == SteamSetupStepState.Pending) LunetStyle.secondary else LunetStyle.onAccent)
            row.badge.background = LunetStyle.shape(activity, tint, 12, tint)
            row.title.setTextColor(when (state) {
                SteamSetupStepState.Done -> LunetStyle.secondary
                SteamSetupStepState.Pending -> LunetStyle.muted
                else -> tint
            })
            val status = when (state) {
                SteamSetupStepState.Done -> uiText(R.string.steam_done)
                SteamSetupStepState.Active -> uiText(R.string.steam_active)
                SteamSetupStepState.Failed -> uiText(R.string.steam_failed)
                SteamSetupStepState.Pending -> uiText(R.string.steam_pending)
            }
            row.title.contentDescription = uiText(R.string.steam_step_status, row.title.text, status)
        }
        previous = model
    }
}

/** Keeps the same download alive when [LinuxSessionActivity] reattaches to the setup screen. */
internal object SteamBootstrapFlow {
    private val main = Handler(Looper.getMainLooper())
    private var active: Install? = null

    private class Install(val steamDir: File) {
        val cancellation = SteamBootstrap.Cancellation()
        var activity: WeakReference<Activity>? = null
        var overlay: WeakReference<SteamSetupOverlay>? = null
        var onReady: (() -> Unit)? = null
        var onCancel: (() -> Unit)? = null
        var progress = SteamBootstrap.Progress(SteamBootstrap.Phase.Manifest)
        var lastKnownTotal: Long = 0L
    }

    /** Attach [overlay] and start (or re-attach to) the first-run ARM64 Steam bootstrap download. */
    fun startInline(
        activity: Activity,
        steamDir: File,
        overlay: SteamSetupOverlay,
        onReady: () -> Unit,
        onCancel: () -> Unit,
    ) {
        if (SteamBootstrap.ready(steamDir)) {
            overlay.render(SteamSetupUiModel.completed())
            onReady()
            return
        }
        val running = active
        if (running != null && running.steamDir.absoluteFile == steamDir.absoluteFile) {
            running.activity = WeakReference(activity)
            running.overlay = WeakReference(overlay)
            running.onReady = onReady
            running.onCancel = onCancel
            overlay.render(SteamSetupUiModel.fromProgress(running.progress))
            return
        }
        if (StorageScreen.sessionLive()) {
            overlay.render(
                SteamSetupUiModel.failed(
                    phase = SteamBootstrap.Phase.Manifest,
                    detail = uiText(R.string.steam_end_session),
                    retainedBytes = SteamBootstrap.retainedPartBytes(steamDir),
                ),
            )
            return
        }
        val job = Install(steamDir).apply {
            this.activity = WeakReference(activity)
            this.overlay = WeakReference(overlay)
            this.onReady = onReady
            this.onCancel = onCancel
        }
        active = job
        overlay.render(SteamSetupUiModel.fromProgress(job.progress))

        ComponentManager.submit({
            if (StorageScreen.sessionLive()) throw SessionActiveException(StoragePolicy.SESSION_LIVE)
            var lastTime = 0L
            var lastPhase: SteamBootstrap.Phase? = null
            var lastRetry = -1
            SteamBootstrap.ensure(steamDir, job.cancellation) { p ->
                val now = SystemClock.elapsedRealtime()
                if (p.total > 0L) job.lastKnownTotal = p.total
                if (p.phase != lastPhase || p.retryWaitSec != lastRetry || now - lastTime >= 150L || (p.total > 0L && p.bytes == p.total)) {
                    lastPhase = p.phase
                    lastRetry = p.retryWaitSec
                    lastTime = now
                    main.post {
                        job.progress = p
                        job.overlay?.get()?.render(SteamSetupUiModel.fromProgress(p))
                    }
                }
            }
        }) { result ->
            main.post { finish(job, result) }
        }
    }

    /** Cancel any active download triggered for [overlay] and clear callbacks. */
    fun cancelInline(overlay: SteamSetupOverlay) {
        val job = active
        if (job != null && job.overlay?.get() === overlay) {
            job.cancellation.cancel()
        }
    }

    /** Detach [overlay] on Activity destroy without cancelling an in-flight download unnecessarily. */
    fun detachOverlay(overlay: SteamSetupOverlay) {
        val job = active
        if (job != null && job.overlay?.get() === overlay) {
            job.overlay = null
            job.activity = null
            job.onReady = null
            job.onCancel = null
        }
    }

    private fun finish(job: Install, result: Result<Unit>) {
        if (active === job) active = null
        val act = job.activity?.get()?.takeUnless { it.isFinishing || it.isDestroyed } ?: return
        val ov = job.overlay?.get() ?: return
        result.fold(
            onSuccess = {
                if (job.cancellation.cancelled) {
                    job.onCancel?.invoke()
                } else {
                    ov.render(SteamSetupUiModel.completed(job.lastKnownTotal))
                    main.postDelayed({
                        if (!act.isFinishing && !act.isDestroyed) {
                            job.onReady?.invoke()
                        }
                    }, 220L)
                }
            },
            onFailure = { error ->
                if (job.cancellation.cancelled || error is SteamBootstrap.Cancelled) {
                    job.onCancel?.invoke()
                } else {
                    val retained = SteamBootstrap.retainedPartBytes(job.steamDir)
                    val friendly = SteamBootstrap.friendlyError(error)
                    ov.render(
                        SteamSetupUiModel.failed(
                            phase = job.progress.phase,
                            detail = friendly,
                            retainedBytes = retained,
                            totalBytes = job.lastKnownTotal,
                        ),
                    )
                }
            },
        )
    }
}
