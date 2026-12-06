package com.kargalar.noteon;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicLong;

public final class BackgroundSyncJob extends JobService {
    private static final int JOB_ID = 42739;
    private static final long INTERVAL_MS = 30 * 60 * 1000L;
    private static final AtomicLong TOKENS = new AtomicLong();
    private final ExecutorService executor = Executors.newSingleThreadExecutor();
    private final Handler main = new Handler(Looper.getMainLooper());
    private long currentToken;

    static void schedule(Context context, boolean paired) {
        JobScheduler scheduler = context.getSystemService(JobScheduler.class);
        if (!paired) {
            scheduler.cancel(JOB_ID);
            return;
        }
        if (scheduler.getPendingJob(JOB_ID) != null) return;
        JobInfo.Builder job = new JobInfo.Builder(JOB_ID, new ComponentName(context, BackgroundSyncJob.class))
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPeriodic(INTERVAL_MS)
            .setPersisted(true);
        if (Build.VERSION.SDK_INT >= 26) job.setRequiresBatteryNotLow(true);
        if (scheduler.schedule(job.build()) != JobScheduler.RESULT_SUCCESS) {
            Log.w("Noteon", "Could not schedule background sync.");
        }
    }

    private native void nativeToken(long token, boolean active);
    private native void nativeSync(String directory, long token);

    @Override public boolean onStartJob(JobParameters params) {
        System.loadLibrary("noteon");
        long token = TOKENS.incrementAndGet();
        currentToken = token;
        nativeToken(token, true);
        String directory = new File(getFilesDir(), "workspace").getAbsolutePath();
        executor.execute(() -> {
            try {
                nativeSync(directory, token);
            } finally {
                main.post(() -> {
                    if (currentToken == token) {
                        stopSync();
                        jobFinished(params, false);
                    }
                });
            }
        });
        return true;
    }

    private void stopSync() {
        if (currentToken != 0) nativeToken(currentToken, false);
        currentToken = 0;
    }

    @Override public boolean onStopJob(JobParameters params) {
        stopSync();
        return false;
    }

    @Override public void onDestroy() {
        stopSync();
        executor.shutdown();
        super.onDestroy();
    }
}
