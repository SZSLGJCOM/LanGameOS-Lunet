package com.langame.lunet

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle

/** Scheduled by the main process after first presentation and normal session teardown.
 * Pre-launch reconciliation remains available if the OS defers or cancels background work. */
class SaveSyncJob : JobService() {
    private val running = java.util.concurrent.ConcurrentHashMap<Int, JobParameters>()

    override fun onStartJob(params: JobParameters): Boolean {
        val key = params.extras.getString(GAME) ?: return false
        if (!SaveSyncStorage.enabled(this, key)) return false
        running[params.jobId] = params
        val context = applicationContext
        ComponentManager.submit({
            SaveSyncStorage.sync(context, key, uploadOnly = true) { running[params.jobId] === params }
        }) { result ->
            Handler(Looper.getMainLooper()).post {
                if (running.remove(params.jobId, params)) {
                    // Native stop can outlive Service teardown. Retry the busy lease only once.
                    if (result.exceptionOrNull() is RuntimeDataLease.Busy && !params.extras.getBoolean(RETRY)) {
                        jobFinished(params, false)
                        enqueue(context, key, retry = true)
                    } else jobFinished(params, false)
                }
            }
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        running.remove(params.jobId, params)
        return false
    }

    companion object {
        private const val GAME = "game"
        private const val RETRY = "retry"

        internal fun enqueue(context: Context, key: String, retry: Boolean = false) {
            if (!SaveSyncStorage.enabled(context, key)) return
            val scheduler = context.getSystemService(JobScheduler::class.java) ?: return
            val data = PersistableBundle().apply { putString(GAME, key); putBoolean(RETRY, retry) }
            val job = JobInfo.Builder(key.hashCode() and Int.MAX_VALUE, ComponentName(context, SaveSyncJob::class.java))
                .setExtras(data).setMinimumLatency(if (retry) 30_000L else 2_500L).build()
            try {
                if (scheduler.schedule(job) != JobScheduler.RESULT_SUCCESS)
                    android.util.Log.w("SaveSync", "Background sync deferred to next launch")
            } catch (_: IllegalStateException) {
                android.util.Log.w("SaveSync", "Job quota reached. Will check on next launch")
            }
        }
    }
}
