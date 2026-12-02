package com.kargalar.noteon;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.ImageDecoder;
import android.graphics.Matrix;
import android.graphics.SurfaceTexture;
import android.graphics.Typeface;
import android.graphics.drawable.AnimatedImageDrawable;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.ExifInterface;
import android.media.MediaPlayer;
import android.media.PlaybackParams;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.GestureDetector;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.TextureView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.SeekBar;
import android.widget.TextView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.IOException;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;

public final class MediaViewerActivity extends Activity implements TextureView.SurfaceTextureListener {
    public static final String EXTRA_PATHS = "paths";
    public static final String EXTRA_KINDS = "kinds";
    public static final String EXTRA_INDEX = "index";

    private static final int KIND_IMAGE = 0;
    private static final int KIND_VIDEO = 1;
    private static final int MAX_IMAGE_DIM = 4096;
    private static final float[] PLAYBACK_SPEEDS = {0.5f, 1.0f, 1.25f, 1.5f, 2.0f};
    private static final long CONTROLS_HIDE_DELAY_MS = 3500L;

    private String[] paths = new String[0];
    private int[] kinds = new int[0];
    private int currentIndex;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final ExecutorService imageLoader = Executors.newSingleThreadExecutor(runnable -> {
        Thread thread = new Thread(runnable, "Noteon media decode");
        thread.setDaemon(true);
        return thread;
    });
    private final AtomicInteger loadGeneration = new AtomicInteger();

    private FrameLayout rootLayout;
    private View backdropView;
    private FrameLayout stageContainer;
    private ZoomableImageView imageView;
    private TextureView videoView;
    private ProgressBar loadingIndicator;
    private LinearLayout errorPanel;
    private TextView errorMessageView;

    private LinearLayout topBar;
    private TextView titleView;
    private TextView subtitleView;

    private LinearLayout videoCenterControls;
    private TextView playPauseButton;
    private TextView seekFeedbackPill;

    private LinearLayout bottomVideoBar;
    private TextView elapsedView;
    private SeekBar seekBar;
    private TextView durationView;
    private TextView muteButton;
    private TextView speedButton;
    private TextView fitFillButton;
    private TextView rotateButton;

    private TextView prevGalleryButton;
    private TextView nextGalleryButton;

    private int insetLeft;
    private int insetTop;
    private int insetRight;
    private int insetBottom;

    private boolean chromeVisible = true;
    private boolean videoFillMode;
    private boolean muted;
    private int speedIndex = 1;

    private MediaPlayer mediaPlayer;
    private Surface videoSurface;
    private boolean mediaPrepared;
    private boolean mediaCompleted;
    private int videoWidth;
    private int videoHeight;
    private int savedPositionMs;
    private boolean wasPlayingBeforePause;
    private boolean isScrubbing;
    private String mediaDimensionsText = "";

    private AudioManager audioManager;
    private AudioFocusRequest audioFocusRequest;
    private final AudioManager.OnAudioFocusChangeListener audioFocusListener = focusChange -> {
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS
            || focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            pauseVideo();
        }
    };

    private OnBackInvokedCallback backCallback;

    private final Runnable hideControlsRunnable = () -> {
        if (isCurrentVideo() && mediaPlayer != null && isPlayingSafe()) {
            setChromeVisible(false);
        }
    };

    private final Runnable hideSeekFeedbackRunnable = () -> {
        if (seekFeedbackPill != null) {
            seekFeedbackPill.animate().alpha(0.0f).setDuration(180)
                .withEndAction(() -> seekFeedbackPill.setVisibility(View.GONE)).start();
        }
    };

    private final Runnable progressLoopRunnable = new Runnable() {
        @Override
        public void run() {
            updateVideoProgress();
            if (isCurrentVideo() && mediaPrepared && isPlayingSafe()) {
                mainHandler.postDelayed(this, 100L);
            }
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN);
        audioManager = (AudioManager) getSystemService(Context.AUDIO_SERVICE);

        Intent intent = getIntent();
        String[] extraPaths = intent.getStringArrayExtra(EXTRA_PATHS);
        int[] extraKinds = intent.getIntArrayExtra(EXTRA_KINDS);
        int extraIndex = intent.getIntExtra(EXTRA_INDEX, 0);
        if (extraPaths == null || extraPaths.length == 0) {
            finish();
            return;
        }
        paths = extraPaths;
        kinds = new int[paths.length];
        if (extraKinds != null) {
            for (int i = 0; i < paths.length; i++) {
                kinds[i] = i < extraKinds.length ? extraKinds[i] : KIND_IMAGE;
            }
        }
        currentIndex = Math.max(0, Math.min(extraIndex, paths.length - 1));

        buildUi();
        setContentView(rootLayout);
        setupInsetsAndBack();
        showItem(currentIndex);
    }

    private void buildUi() {
        rootLayout = new FrameLayout(this);
        rootLayout.setBackgroundColor(Color.TRANSPARENT);

        backdropView = new View(this);
        backdropView.setBackgroundColor(Color.BLACK);
        rootLayout.addView(backdropView, new FrameLayout.LayoutParams(-1, -1));

        stageContainer = new FrameLayout(this);
        rootLayout.addView(stageContainer, new FrameLayout.LayoutParams(-1, -1));

        imageView = new ZoomableImageView(this);
        imageView.setVisibility(View.GONE);
        imageView.setListener(new ZoomableImageView.Listener() {
            @Override
            public void onSingleTap() {
                setChromeVisible(!chromeVisible);
            }

            @Override
            public void onDismissDrag(float dy, float progress) {
                stageContainer.setTranslationY(dy);
                float scale = 1.0f - progress * 0.14f;
                stageContainer.setScaleX(scale);
                stageContainer.setScaleY(scale);
                backdropView.setAlpha(Math.max(0.25f, 1.0f - progress * 0.72f));
            }

            @Override
            public void onDismissRelease(float dy, float velocityY) {
                float threshold = dp(110);
                if (Math.abs(dy) > threshold || Math.abs(velocityY) > dp(900)) {
                    finish();
                } else {
                    stageContainer.animate().translationY(0.0f).scaleX(1.0f).scaleY(1.0f).setDuration(180).start();
                    backdropView.animate().alpha(1.0f).setDuration(180).start();
                }
            }

            @Override
            public boolean canSwipeHorizontal() {
                return paths.length > 1;
            }

            @Override
            public void onHorizontalDrag(float dx) {
                if ((currentIndex == 0 && dx > 0) || (currentIndex == paths.length - 1 && dx < 0)) {
                    stageContainer.setTranslationX(dx * 0.25f);
                } else {
                    stageContainer.setTranslationX(dx);
                }
            }

            @Override
            public void onHorizontalRelease(float dx, float velocityX) {
                float threshold = Math.max(dp(72), stageContainer.getWidth() * 0.2f);
                if (dx < -threshold || velocityX < -dp(750)) {
                    if (currentIndex + 1 < paths.length) {
                        stageContainer.setTranslationX(0.0f);
                        showItem(currentIndex + 1);
                        return;
                    }
                } else if (dx > threshold || velocityX > dp(750)) {
                    if (currentIndex > 0) {
                        stageContainer.setTranslationX(0.0f);
                        showItem(currentIndex - 1);
                        return;
                    }
                }
                stageContainer.animate().translationX(0.0f).setDuration(180).start();
            }
        });
        stageContainer.addView(imageView, new FrameLayout.LayoutParams(-1, -1));

        videoView = new TextureView(this);
        videoView.setVisibility(View.GONE);
        videoView.setSurfaceTextureListener(this);
        setupVideoTouchHandler();
        FrameLayout.LayoutParams videoLp = new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER);
        stageContainer.addView(videoView, videoLp);

        loadingIndicator = new ProgressBar(this);
        loadingIndicator.setVisibility(View.GONE);
        rootLayout.addView(loadingIndicator, new FrameLayout.LayoutParams(dp(44), dp(44), Gravity.CENTER));

        buildErrorPanel();
        rootLayout.addView(errorPanel, new FrameLayout.LayoutParams(-1, -2, Gravity.CENTER));

        buildTopBar();
        rootLayout.addView(topBar, new FrameLayout.LayoutParams(-1, -2, Gravity.TOP));

        buildVideoOverlays();
        rootLayout.addView(videoCenterControls, new FrameLayout.LayoutParams(-2, -2, Gravity.CENTER));
        rootLayout.addView(seekFeedbackPill, new FrameLayout.LayoutParams(-2, -2, Gravity.CENTER));
        rootLayout.addView(bottomVideoBar, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));

        buildGalleryArrows();
        rootLayout.addView(prevGalleryButton, new FrameLayout.LayoutParams(dp(44), dp(56), Gravity.START | Gravity.CENTER_VERTICAL));
        rootLayout.addView(nextGalleryButton, new FrameLayout.LayoutParams(dp(44), dp(56), Gravity.END | Gravity.CENTER_VERTICAL));
    }

    private void buildErrorPanel() {
        errorPanel = new LinearLayout(this);
        errorPanel.setOrientation(LinearLayout.VERTICAL);
        errorPanel.setGravity(Gravity.CENTER);
        errorPanel.setPadding(dp(24), dp(24), dp(24), dp(24));
        errorPanel.setVisibility(View.GONE);

        errorMessageView = new TextView(this);
        errorMessageView.setTextColor(Color.WHITE);
        errorMessageView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        errorMessageView.setGravity(Gravity.CENTER);
        errorPanel.addView(errorMessageView);

        LinearLayout buttons = new LinearLayout(this);
        buttons.setOrientation(LinearLayout.HORIZONTAL);
        buttons.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams buttonsLp = new LinearLayout.LayoutParams(-2, -2);
        buttonsLp.topMargin = dp(16);
        errorPanel.addView(buttons, buttonsLp);

        Button externalBtn = new Button(this);
        externalBtn.setText("Open in another app");
        externalBtn.setOnClickListener(v -> NoteonActivity.openFileExternal(this, currentPath()));
        buttons.addView(externalBtn);

        Button closeBtn = new Button(this);
        closeBtn.setText("Close");
        LinearLayout.LayoutParams closeLp = new LinearLayout.LayoutParams(-2, -2);
        closeLp.leftMargin = dp(12);
        closeBtn.setOnClickListener(v -> finish());
        buttons.addView(closeBtn, closeLp);
    }

    private void buildTopBar() {
        topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setBackground(new GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            new int[]{0xD9000000, 0x00000000}
        ));

        TextView backButton = makeIconButton("←", 22, v -> finish());
        backButton.setContentDescription("Back");
        topBar.addView(backButton, new LinearLayout.LayoutParams(dp(48), dp(48)));

        LinearLayout titleStack = new LinearLayout(this);
        titleStack.setOrientation(LinearLayout.VERTICAL);
        titleStack.setPadding(dp(6), 0, dp(6), 0);

        titleView = new TextView(this);
        titleView.setTextColor(Color.WHITE);
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        titleView.setTypeface(Typeface.DEFAULT_BOLD);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        titleStack.addView(titleView);

        subtitleView = new TextView(this);
        subtitleView.setTextColor(0xBFFFFFFF);
        subtitleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        subtitleView.setSingleLine(true);
        titleStack.addView(subtitleView);

        topBar.addView(titleStack, new LinearLayout.LayoutParams(0, -2, 1.0f));

        TextView shareBtn = makeIconButton("⤴", 20, v -> NoteonActivity.shareFile(this, currentPath()));
        shareBtn.setContentDescription("Share");
        topBar.addView(shareBtn, new LinearLayout.LayoutParams(dp(48), dp(48)));

        TextView externalBtn = makeIconButton("↗", 20, v -> NoteonActivity.openFileExternal(this, currentPath()));
        externalBtn.setContentDescription("Open externally");
        topBar.addView(externalBtn, new LinearLayout.LayoutParams(dp(48), dp(48)));
    }

    private void buildVideoOverlays() {
        videoCenterControls = new LinearLayout(this);
        videoCenterControls.setOrientation(LinearLayout.HORIZONTAL);
        videoCenterControls.setGravity(Gravity.CENTER);
        videoCenterControls.setVisibility(View.GONE);

        TextView rewindBtn = makeRoundPillButton("↺ 10s", 14, v -> seekRelative(-10_000));
        LinearLayout.LayoutParams rwLp = new LinearLayout.LayoutParams(dp(64), dp(48));
        rwLp.rightMargin = dp(20);
        videoCenterControls.addView(rewindBtn, rwLp);

        playPauseButton = new TextView(this);
        playPauseButton.setText("⏸");
        playPauseButton.setTextColor(Color.WHITE);
        playPauseButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, 26);
        playPauseButton.setGravity(Gravity.CENTER);
        playPauseButton.setBackground(makeCircleDrawable(0xAA000000, 0x66FFFFFF, dp(1)));
        playPauseButton.setOnClickListener(v -> togglePlayPause());
        videoCenterControls.addView(playPauseButton, new LinearLayout.LayoutParams(dp(68), dp(68)));

        TextView forwardBtn = makeRoundPillButton("10s ↻", 14, v -> seekRelative(10_000));
        LinearLayout.LayoutParams fwLp = new LinearLayout.LayoutParams(dp(64), dp(48));
        fwLp.leftMargin = dp(20);
        videoCenterControls.addView(forwardBtn, fwLp);

        seekFeedbackPill = new TextView(this);
        seekFeedbackPill.setTextColor(Color.WHITE);
        seekFeedbackPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        seekFeedbackPill.setTypeface(Typeface.DEFAULT_BOLD);
        seekFeedbackPill.setPadding(dp(18), dp(10), dp(18), dp(10));
        seekFeedbackPill.setBackground(makePillDrawable(0xB3000000, 0x44FFFFFF, dp(1)));
        seekFeedbackPill.setVisibility(View.GONE);

        bottomVideoBar = new LinearLayout(this);
        bottomVideoBar.setOrientation(LinearLayout.VERTICAL);
        bottomVideoBar.setVisibility(View.GONE);
        bottomVideoBar.setBackground(new GradientDrawable(
            GradientDrawable.Orientation.BOTTOM_TOP,
            new int[]{0xE6000000, 0x00000000}
        ));

        LinearLayout scrubRow = new LinearLayout(this);
        scrubRow.setOrientation(LinearLayout.HORIZONTAL);
        scrubRow.setGravity(Gravity.CENTER_VERTICAL);
        scrubRow.setPadding(dp(12), dp(16), dp(12), dp(4));

        elapsedView = new TextView(this);
        elapsedView.setText("0:00");
        elapsedView.setTextColor(Color.WHITE);
        elapsedView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        scrubRow.addView(elapsedView);

        seekBar = new SeekBar(this);
        seekBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar bar, int progress, boolean fromUser) {
                if (fromUser && mediaPrepared) {
                    elapsedView.setText(formatDuration(progress));
                }
            }

            @Override
            public void onStartTrackingTouch(SeekBar bar) {
                isScrubbing = true;
                mainHandler.removeCallbacks(hideControlsRunnable);
            }

            @Override
            public void onStopTrackingTouch(SeekBar bar) {
                isScrubbing = false;
                if (mediaPlayer != null && mediaPrepared) {
                    try {
                        mediaPlayer.seekTo(bar.getProgress());
                        savedPositionMs = bar.getProgress();
                        if (mediaCompleted && bar.getProgress() < bar.getMax()) {
                            mediaCompleted = false;
                            updatePlayButtonIcon();
                        }
                    } catch (IllegalStateException ignored) {
                    }
                }
                scheduleControlsAutoHide();
            }
        });
        LinearLayout.LayoutParams seekLp = new LinearLayout.LayoutParams(0, -2, 1.0f);
        seekLp.leftMargin = dp(8);
        seekLp.rightMargin = dp(8);
        scrubRow.addView(seekBar, seekLp);

        durationView = new TextView(this);
        durationView.setText("0:00");
        durationView.setTextColor(0xBFFFFFFF);
        durationView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        scrubRow.addView(durationView);

        bottomVideoBar.addView(scrubRow);

        LinearLayout actionRow = new LinearLayout(this);
        actionRow.setOrientation(LinearLayout.HORIZONTAL);
        actionRow.setGravity(Gravity.CENTER_VERTICAL);
        actionRow.setPadding(dp(12), dp(4), dp(12), dp(8));

        muteButton = makeControlChip("🔊 Sound", v -> toggleMute());
        actionRow.addView(muteButton, chipLayoutParams());

        speedButton = makeControlChip("1x", v -> cycleSpeed());
        actionRow.addView(speedButton, chipLayoutParams());

        fitFillButton = makeControlChip("Fit", v -> toggleFitFill());
        actionRow.addView(fitFillButton, chipLayoutParams());

        View spacer = new View(this);
        actionRow.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1.0f));

        rotateButton = makeControlChip("⟳ Rotate", v -> toggleOrientation());
        actionRow.addView(rotateButton, new LinearLayout.LayoutParams(-2, dp(36)));

        bottomVideoBar.addView(actionRow);
    }

    private void buildGalleryArrows() {
        prevGalleryButton = makeRoundPillButton("‹", 24, v -> {
            if (currentIndex > 0) showItem(currentIndex - 1);
        });
        nextGalleryButton = makeRoundPillButton("›", 24, v -> {
            if (currentIndex + 1 < paths.length) showItem(currentIndex + 1);
        });
        prevGalleryButton.setVisibility(View.GONE);
        nextGalleryButton.setVisibility(View.GONE);
    }

    private void setupInsetsAndBack() {
        rootLayout.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                var bounds = insets.getInsetsIgnoringVisibility(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                insetLeft = bounds.left;
                insetTop = bounds.top;
                insetRight = bounds.right;
                insetBottom = bounds.bottom;
            } else {
                insetLeft = insets.getSystemWindowInsetLeft();
                insetTop = insets.getSystemWindowInsetTop();
                insetRight = insets.getSystemWindowInsetRight();
                insetBottom = insets.getSystemWindowInsetBottom();
            }
            applyChromePadding();
            return insets;
        });
        rootLayout.requestApplyInsets();

        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = this::finish;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
        }
    }

    private void applyChromePadding() {
        topBar.setPadding(insetLeft + dp(6), insetTop + dp(4), insetRight + dp(6), dp(14));
        bottomVideoBar.setPadding(insetLeft, 0, insetRight, insetBottom + dp(8));
        FrameLayout.LayoutParams prevLp = (FrameLayout.LayoutParams) prevGalleryButton.getLayoutParams();
        prevLp.leftMargin = insetLeft + dp(8);
        prevGalleryButton.setLayoutParams(prevLp);
        FrameLayout.LayoutParams nextLp = (FrameLayout.LayoutParams) nextGalleryButton.getLayoutParams();
        nextLp.rightMargin = insetRight + dp(8);
        nextGalleryButton.setLayoutParams(nextLp);
    }

    private void setupVideoTouchHandler() {
        float slop = ViewConfiguration.get(this).getScaledTouchSlop();
        GestureDetector detector = new GestureDetector(this, new GestureDetector.SimpleOnGestureListener() {
            @Override
            public boolean onDown(MotionEvent e) {
                return true;
            }

            @Override
            public boolean onSingleTapConfirmed(MotionEvent e) {
                setChromeVisible(!chromeVisible);
                return true;
            }

            @Override
            public boolean onDoubleTap(MotionEvent e) {
                int width = videoView.getWidth();
                if (width <= 0) return false;
                if (e.getX() < width * 0.35f) {
                    seekRelative(-10_000);
                    showSeekFeedback("« 10s");
                    return true;
                } else if (e.getX() > width * 0.65f) {
                    seekRelative(10_000);
                    showSeekFeedback("10s »");
                    return true;
                } else {
                    togglePlayPause();
                    return true;
                }
            }
        });

        videoView.setOnTouchListener(new View.OnTouchListener() {
            private float downX;
            private float downY;
            private float lastDy;
            private float lastDx;
            private int mode; // 0 none, 1 vertical dismiss, 2 horizontal swipe

            @Override
            public boolean onTouch(View view, MotionEvent event) {
                detector.onTouchEvent(event);
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN -> {
                        downX = event.getX();
                        downY = event.getY();
                        lastDx = 0.0f;
                        lastDy = 0.0f;
                        mode = 0;
                    }
                    case MotionEvent.ACTION_MOVE -> {
                        float dx = event.getX() - downX;
                        float dy = event.getY() - downY;
                        if (mode == 0) {
                            if (Math.abs(dy) > slop && Math.abs(dy) > Math.abs(dx) * 1.15f) {
                                mode = 1;
                            } else if (paths.length > 1 && Math.abs(dx) > slop && Math.abs(dx) > Math.abs(dy) * 1.15f) {
                                mode = 2;
                            }
                        }
                        if (mode == 1) {
                            lastDy = dy;
                            float progress = Math.min(1.0f, Math.abs(dy) / Math.max(dp(180), stageContainer.getHeight() * 0.25f));
                            stageContainer.setTranslationY(dy);
                            float scale = 1.0f - progress * 0.14f;
                            stageContainer.setScaleX(scale);
                            stageContainer.setScaleY(scale);
                            backdropView.setAlpha(Math.max(0.25f, 1.0f - progress * 0.72f));
                        } else if (mode == 2) {
                            lastDx = dx;
                            stageContainer.setTranslationX(dx);
                        }
                    }
                    case MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        if (mode == 1) {
                            if (Math.abs(lastDy) > dp(110)) {
                                finish();
                            } else {
                                stageContainer.animate().translationY(0.0f).scaleX(1.0f).scaleY(1.0f).setDuration(180).start();
                                backdropView.animate().alpha(1.0f).setDuration(180).start();
                            }
                        } else if (mode == 2) {
                            float threshold = Math.max(dp(72), stageContainer.getWidth() * 0.2f);
                            stageContainer.animate().translationX(0.0f).setDuration(180).start();
                            if (lastDx < -threshold && currentIndex + 1 < paths.length) {
                                showItem(currentIndex + 1);
                            } else if (lastDx > threshold && currentIndex > 0) {
                                showItem(currentIndex - 1);
                            }
                        }
                        mode = 0;
                    }
                }
                return true;
            }
        });
    }

    private void showItem(int index) {
        currentIndex = Math.max(0, Math.min(index, paths.length - 1));
        loadGeneration.incrementAndGet();
        mainHandler.removeCallbacks(hideControlsRunnable);
        mainHandler.removeCallbacks(progressLoopRunnable);
        releaseMediaPlayer();

        stageContainer.setTranslationX(0.0f);
        stageContainer.setTranslationY(0.0f);
        stageContainer.setScaleX(1.0f);
        stageContainer.setScaleY(1.0f);
        backdropView.setAlpha(1.0f);

        mediaDimensionsText = "";
        savedPositionMs = 0;
        wasPlayingBeforePause = true;
        mediaPrepared = false;
        mediaCompleted = false;
        videoWidth = 0;
        videoHeight = 0;

        errorPanel.setVisibility(View.GONE);
        loadingIndicator.setVisibility(View.VISIBLE);
        updateHeader();
        setChromeVisible(true);

        if (isCurrentVideo()) {
            imageView.setImageDrawable(null);
            imageView.setVisibility(View.GONE);
            videoView.setVisibility(View.VISIBLE);
            seekBar.setProgress(0);
            seekBar.setMax(0);
            elapsedView.setText("0:00");
            durationView.setText("0:00");
            if (videoSurface != null) {
                startVideoPlayback(videoSurface);
            }
        } else {
            videoView.setVisibility(View.GONE);
            videoCenterControls.setVisibility(View.GONE);
            bottomVideoBar.setVisibility(View.GONE);
            imageView.setVisibility(View.VISIBLE);
            imageView.resetZoom();
            loadImageAsync(currentPath(), loadGeneration.get());
        }
    }

    private void loadImageAsync(String path, int generation) {
        imageLoader.execute(() -> {
            Drawable loaded = null;
            String dims = "";
            try {
                File file = new File(path);
                if (file.isFile()) {
                    if (Build.VERSION.SDK_INT >= 28) {
                        final int[] sizeHolder = new int[2];
                        ImageDecoder.Source source = ImageDecoder.createSource(file);
                        loaded = ImageDecoder.decodeDrawable(source, (decoder, info, src) -> {
                            int w = info.getSize().getWidth();
                            int h = info.getSize().getHeight();
                            sizeHolder[0] = w;
                            sizeHolder[1] = h;
                            int maxSide = Math.max(w, h);
                            if (maxSide > MAX_IMAGE_DIM && maxSide > 0) {
                                float scale = (float) MAX_IMAGE_DIM / maxSide;
                                decoder.setTargetSize(
                                    Math.max(1, Math.round(w * scale)),
                                    Math.max(1, Math.round(h * scale))
                                );
                            }
                        });
                        if (sizeHolder[0] > 0 && sizeHolder[1] > 0) {
                            dims = sizeHolder[0] + " × " + sizeHolder[1];
                        }
                    } else {
                        BitmapFactory.Options bounds = new BitmapFactory.Options();
                        bounds.inJustDecodeBounds = true;
                        BitmapFactory.decodeFile(path, bounds);
                        int origW = bounds.outWidth;
                        int origH = bounds.outHeight;
                        BitmapFactory.Options opts = new BitmapFactory.Options();
                        opts.inSampleSize = 1;
                        while (Math.max(origW, origH) / opts.inSampleSize > MAX_IMAGE_DIM) {
                            opts.inSampleSize *= 2;
                        }
                        Bitmap bitmap = BitmapFactory.decodeFile(path, opts);
                        if (bitmap != null) {
                            bitmap = applyExifOrientation(path, bitmap);
                            dims = bitmap.getWidth() + " × " + bitmap.getHeight();
                            loaded = new BitmapDrawable(getResources(), bitmap);
                        }
                    }
                }
            } catch (IOException | RuntimeException ignored) {
                loaded = null;
            }

            final Drawable finalDrawable = loaded;
            final String finalDims = dims;
            mainHandler.post(() -> {
                if (isFinishing() || generation != loadGeneration.get()) return;
                loadingIndicator.setVisibility(View.GONE);
                if (finalDrawable == null) {
                    showError("Could not display this image.");
                    return;
                }
                mediaDimensionsText = finalDims;
                updateHeader();
                imageView.setImageDrawable(finalDrawable);
                if (Build.VERSION.SDK_INT >= 28 && finalDrawable instanceof AnimatedImageDrawable animated) {
                    animated.start();
                }
            });
        });
    }

    private static Bitmap applyExifOrientation(String path, Bitmap bitmap) {
        try {
            ExifInterface exif = new ExifInterface(path);
            int orientation = exif.getAttributeInt(
                ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL);
            Matrix matrix = new Matrix();
            switch (orientation) {
                case ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1, 1);
                case ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180);
                case ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1, -1);
                case ExifInterface.ORIENTATION_TRANSPOSE -> { matrix.postRotate(90); matrix.postScale(-1, 1); }
                case ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90);
                case ExifInterface.ORIENTATION_TRANSVERSE -> { matrix.postRotate(270); matrix.postScale(-1, 1); }
                case ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270);
                default -> { return bitmap; }
            }
            Bitmap rotated = Bitmap.createBitmap(bitmap, 0, 0, bitmap.getWidth(), bitmap.getHeight(), matrix, true);
            if (rotated != bitmap) bitmap.recycle();
            return rotated;
        } catch (IOException | RuntimeException ignored) {
            return bitmap;
        }
    }

    private void startVideoPlayback(Surface surface) {
        releaseMediaPlayer();
        File file = new File(currentPath());
        if (!file.isFile()) {
            loadingIndicator.setVisibility(View.GONE);
            showError("This video file is unavailable on this device.");
            return;
        }

        loadingIndicator.setVisibility(View.VISIBLE);
        errorPanel.setVisibility(View.GONE);

        MediaPlayer player = new MediaPlayer();
        mediaPlayer = player;
        mediaPrepared = false;
        mediaCompleted = false;

        try {
            player.setAudioAttributes(new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                .build());
            player.setSurface(surface);
            player.setDataSource(file.getAbsolutePath());

            player.setOnVideoSizeChangedListener((mp, width, height) -> {
                videoWidth = width;
                videoHeight = height;
                if (width > 0 && height > 0) {
                    mediaDimensionsText = width + " × " + height;
                    updateHeader();
                }
                applyVideoTransform();
            });

            player.setOnPreparedListener(mp -> {
                if (player != mediaPlayer) return;
                mediaPrepared = true;
                loadingIndicator.setVisibility(View.GONE);
                int duration = Math.max(0, mp.getDuration());
                seekBar.setMax(duration);
                durationView.setText(formatDuration(duration));
                applyMuteAndSpeed();
                if (savedPositionMs > 0 && savedPositionMs < duration) {
                    mp.seekTo(savedPositionMs);
                }
                if (wasPlayingBeforePause) {
                    requestAudioFocus();
                    mp.start();
                    startProgressLoop();
                    scheduleControlsAutoHide();
                }
                setChromeVisible(chromeVisible);
                updateKeepScreenOn();
                updatePlayButtonIcon();
                updateVideoProgress();
                applyVideoTransform();
            });

            player.setOnBufferingUpdateListener((mp, percent) -> {
                if (mediaPrepared && seekBar.getMax() > 0) {
                    seekBar.setSecondaryProgress(Math.round(seekBar.getMax() * (percent / 100.0f)));
                }
            });

            player.setOnCompletionListener(mp -> {
                if (player != mediaPlayer) return;
                mediaCompleted = true;
                savedPositionMs = 0;
                updateKeepScreenOn();
                updatePlayButtonIcon();
                if (seekBar.getMax() > 0) {
                    seekBar.setProgress(seekBar.getMax());
                    elapsedView.setText(formatDuration(seekBar.getMax()));
                }
                mainHandler.removeCallbacks(progressLoopRunnable);
                setChromeVisible(true);
            });

            player.setOnErrorListener((mp, what, extra) -> {
                if (player != mediaPlayer) return true;
                loadingIndicator.setVisibility(View.GONE);
                releaseMediaPlayer();
                showError("This video format cannot be played here.");
                return true;
            });

            player.prepareAsync();
        } catch (IOException | RuntimeException error) {
            loadingIndicator.setVisibility(View.GONE);
            releaseMediaPlayer();
            showError("Could not open this video.");
        }
    }

    private void releaseMediaPlayer() {
        mainHandler.removeCallbacks(progressLoopRunnable);
        abandonAudioFocus();
        if (mediaPlayer != null) {
            try {
                if (mediaPrepared && isPlayingSafe()) {
                    savedPositionMs = mediaPlayer.getCurrentPosition();
                }
                mediaPlayer.reset();
            } catch (IllegalStateException ignored) {
            }
            mediaPlayer.release();
            mediaPlayer = null;
        }
        mediaPrepared = false;
        updateKeepScreenOn();
    }

    private void togglePlayPause() {
        if (mediaPlayer == null || !mediaPrepared) return;
        if (isPlayingSafe()) {
            pauseVideo();
        } else {
            if (mediaCompleted) {
                mediaPlayer.seekTo(0);
                mediaCompleted = false;
            }
            requestAudioFocus();
            mediaPlayer.start();
            wasPlayingBeforePause = true;
            updateKeepScreenOn();
            updatePlayButtonIcon();
            startProgressLoop();
            scheduleControlsAutoHide();
        }
    }

    private void pauseVideo() {
        if (mediaPlayer != null && mediaPrepared && isPlayingSafe()) {
            try {
                savedPositionMs = mediaPlayer.getCurrentPosition();
                mediaPlayer.pause();
            } catch (IllegalStateException ignored) {
            }
        }
        mainHandler.removeCallbacks(progressLoopRunnable);
        mainHandler.removeCallbacks(hideControlsRunnable);
        updateKeepScreenOn();
        updatePlayButtonIcon();
    }

    private void seekRelative(int deltaMs) {
        if (mediaPlayer == null || !mediaPrepared) return;
        try {
            int duration = Math.max(0, mediaPlayer.getDuration());
            int target = Math.max(0, Math.min(duration, mediaPlayer.getCurrentPosition() + deltaMs));
            mediaPlayer.seekTo(target);
            savedPositionMs = target;
            mediaCompleted = false;
            updateVideoProgress();
            updatePlayButtonIcon();
            scheduleControlsAutoHide();
        } catch (IllegalStateException ignored) {
        }
    }

    private void showSeekFeedback(String label) {
        mainHandler.removeCallbacks(hideSeekFeedbackRunnable);
        seekFeedbackPill.setText(label);
        seekFeedbackPill.setAlpha(1.0f);
        seekFeedbackPill.setVisibility(View.VISIBLE);
        mainHandler.postDelayed(hideSeekFeedbackRunnable, 650L);
    }

    private void toggleMute() {
        muted = !muted;
        applyMuteAndSpeed();
        muteButton.setText(muted ? "🔇 Muted" : "🔊 Sound");
        scheduleControlsAutoHide();
    }

    private void cycleSpeed() {
        speedIndex = (speedIndex + 1) % PLAYBACK_SPEEDS.length;
        float speed = PLAYBACK_SPEEDS[speedIndex];
        speedButton.setText(formatSpeed(speed));
        applyMuteAndSpeed();
        scheduleControlsAutoHide();
    }

    private void toggleFitFill() {
        videoFillMode = !videoFillMode;
        fitFillButton.setText(videoFillMode ? "Fill" : "Fit");
        applyVideoTransform();
        scheduleControlsAutoHide();
    }

    private void toggleOrientation() {
        int current = getResources().getConfiguration().orientation;
        setRequestedOrientation(current == Configuration.ORIENTATION_LANDSCAPE
            ? ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            : ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        scheduleControlsAutoHide();
    }

    private void applyMuteAndSpeed() {
        if (mediaPlayer == null || !mediaPrepared) return;
        float volume = muted ? 0.0f : 1.0f;
        try {
            mediaPlayer.setVolume(volume, volume);
        } catch (IllegalStateException ignored) {
        }
        try {
            boolean wasPlaying = isPlayingSafe();
            PlaybackParams params = mediaPlayer.getPlaybackParams();
            params.setSpeed(PLAYBACK_SPEEDS[speedIndex]);
            mediaPlayer.setPlaybackParams(params);
            if (!wasPlaying && isPlayingSafe()) {
                mediaPlayer.pause();
            }
        } catch (RuntimeException ignored) {
        }
    }

    private void applyVideoTransform() {
        int vw = videoView.getWidth();
        int vh = videoView.getHeight();
        if (vw <= 0 || vh <= 0 || videoWidth <= 0 || videoHeight <= 0) return;

        float viewRatio = (float) vw / vh;
        float videoRatio = (float) videoWidth / videoHeight;
        float sx;
        float sy;
        if (videoFillMode) {
            if (videoRatio > viewRatio) {
                sx = videoRatio / viewRatio;
                sy = 1.0f;
            } else {
                sx = 1.0f;
                sy = viewRatio / videoRatio;
            }
        } else {
            if (videoRatio > viewRatio) {
                sx = 1.0f;
                sy = viewRatio / videoRatio;
            } else {
                sx = videoRatio / viewRatio;
                sy = 1.0f;
            }
        }
        Matrix matrix = new Matrix();
        matrix.setScale(sx, sy, vw * 0.5f, vh * 0.5f);
        videoView.setTransform(matrix);
    }

    private void startProgressLoop() {
        mainHandler.removeCallbacks(progressLoopRunnable);
        mainHandler.post(progressLoopRunnable);
    }

    private void updateVideoProgress() {
        if (mediaPlayer == null || !mediaPrepared || isScrubbing) return;
        try {
            int pos = Math.max(0, mediaPlayer.getCurrentPosition());
            seekBar.setProgress(pos);
            elapsedView.setText(formatDuration(pos));
        } catch (IllegalStateException ignored) {
        }
    }

    private void updatePlayButtonIcon() {
        if (mediaCompleted) {
            playPauseButton.setText("↻");
        } else if (isPlayingSafe()) {
            playPauseButton.setText("⏸");
        } else {
            playPauseButton.setText("▶");
        }
    }

    private void updateKeepScreenOn() {
        if (isCurrentVideo() && isPlayingSafe()) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    private void setChromeVisible(boolean visible) {
        chromeVisible = visible;
        int vis = visible ? View.VISIBLE : View.GONE;
        topBar.setVisibility(vis);

        boolean video = isCurrentVideo();
        boolean hasError = errorPanel.getVisibility() == View.VISIBLE;
        videoCenterControls.setVisibility(visible && video && !hasError && mediaPrepared ? View.VISIBLE : View.GONE);
        bottomVideoBar.setVisibility(visible && video && !hasError ? View.VISIBLE : View.GONE);

        boolean multi = paths.length > 1;
        prevGalleryButton.setVisibility(visible && multi && currentIndex > 0 ? View.VISIBLE : View.GONE);
        nextGalleryButton.setVisibility(visible && multi && currentIndex + 1 < paths.length ? View.VISIBLE : View.GONE);

        updateSystemBarsVisibility(visible);
        if (visible) {
            scheduleControlsAutoHide();
        } else {
            mainHandler.removeCallbacks(hideControlsRunnable);
        }
    }

    private void scheduleControlsAutoHide() {
        mainHandler.removeCallbacks(hideControlsRunnable);
        if (isCurrentVideo() && isPlayingSafe()) {
            mainHandler.postDelayed(hideControlsRunnable, CONTROLS_HIDE_DELAY_MS);
        }
    }

    @SuppressWarnings("deprecation")
    private void updateSystemBarsVisibility(boolean visible) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                if (visible) {
                    controller.show(WindowInsets.Type.systemBars());
                } else {
                    controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                    controller.hide(WindowInsets.Type.systemBars());
                }
            }
        } else {
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION;
            if (!visible) {
                flags |= View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
            }
            getWindow().getDecorView().setSystemUiVisibility(flags);
        }
    }

    private void showError(String message) {
        errorMessageView.setText(message);
        errorPanel.setVisibility(View.VISIBLE);
        videoCenterControls.setVisibility(View.GONE);
        bottomVideoBar.setVisibility(View.GONE);
        setChromeVisible(true);
    }

    private void updateHeader() {
        File file = new File(currentPath());
        titleView.setText(file.getName());
        StringBuilder sub = new StringBuilder();
        if (paths.length > 1) {
            sub.append(currentIndex + 1).append(" / ").append(paths.length);
        } else {
            sub.append(isCurrentVideo() ? "Video" : "Photo");
        }
        if (!mediaDimensionsText.isEmpty()) {
            sub.append("  ·  ").append(mediaDimensionsText);
        }
        subtitleView.setText(sub.toString());
    }

    private boolean isCurrentVideo() {
        return currentIndex >= 0 && currentIndex < kinds.length && kinds[currentIndex] == KIND_VIDEO;
    }

    private String currentPath() {
        return paths[currentIndex];
    }

    private boolean isPlayingSafe() {
        try {
            return mediaPlayer != null && mediaPlayer.isPlaying();
        } catch (IllegalStateException ignored) {
            return false;
        }
    }

    @SuppressWarnings("deprecation")
    private void requestAudioFocus() {
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            if (audioFocusRequest == null) {
                audioFocusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                        .build())
                    .setOnAudioFocusChangeListener(audioFocusListener)
                    .build();
            }
            audioManager.requestAudioFocus(audioFocusRequest);
        } else {
            audioManager.requestAudioFocus(
                audioFocusListener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN);
        }
    }

    @SuppressWarnings("deprecation")
    private void abandonAudioFocus() {
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            if (audioFocusRequest != null) {
                audioManager.abandonAudioFocusRequest(audioFocusRequest);
            }
        } else {
            audioManager.abandonAudioFocus(audioFocusListener);
        }
    }

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture surfaceTexture, int width, int height) {
        videoSurface = new Surface(surfaceTexture);
        if (isCurrentVideo() && mediaPlayer == null) {
            startVideoPlayback(videoSurface);
        } else {
            applyVideoTransform();
        }
    }

    @Override
    public void onSurfaceTextureSizeChanged(SurfaceTexture surfaceTexture, int width, int height) {
        applyVideoTransform();
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture surfaceTexture) {
        releaseMediaPlayer();
        if (videoSurface != null) {
            videoSurface.release();
            videoSurface = null;
        }
        return true;
    }

    @Override
    public void onSurfaceTextureUpdated(SurfaceTexture surfaceTexture) {
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        rootLayout.post(this::applyVideoTransform);
    }

    @Override
    protected void onPause() {
        if (isCurrentVideo()) {
            wasPlayingBeforePause = isPlayingSafe();
            pauseVideo();
        }
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (isCurrentVideo() && mediaPlayer == null && videoSurface != null) {
            startVideoPlayback(videoSurface);
        }
    }

    @Override
    protected void onDestroy() {
        mainHandler.removeCallbacksAndMessages(null);
        releaseMediaPlayer();
        if (videoSurface != null) {
            videoSurface.release();
            videoSurface = null;
        }
        imageLoader.shutdownNow();
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        super.onDestroy();
    }

    @Override
    public void onBackPressed() {
        finish();
    }

    private TextView makeIconButton(String text, float sizeSp, View.OnClickListener click) {
        TextView button = new TextView(this);
        button.setText(text);
        button.setTextColor(Color.WHITE);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
        button.setGravity(Gravity.CENTER);
        button.setOnClickListener(click);
        return button;
    }

    private TextView makeRoundPillButton(String text, float sizeSp, View.OnClickListener click) {
        TextView button = new TextView(this);
        button.setText(text);
        button.setTextColor(Color.WHITE);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
        button.setTypeface(Typeface.DEFAULT_BOLD);
        button.setGravity(Gravity.CENTER);
        button.setBackground(makePillDrawable(0x88000000, 0x44FFFFFF, dp(1)));
        button.setOnClickListener(click);
        return button;
    }

    private TextView makeControlChip(String text, View.OnClickListener click) {
        TextView chip = new TextView(this);
        chip.setText(text);
        chip.setTextColor(Color.WHITE);
        chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        chip.setTypeface(Typeface.DEFAULT_BOLD);
        chip.setGravity(Gravity.CENTER);
        chip.setPadding(dp(12), dp(6), dp(12), dp(6));
        chip.setBackground(makePillDrawable(0x66FFFFFF, 0x33FFFFFF, dp(1)));
        chip.setOnClickListener(click);
        return chip;
    }

    private LinearLayout.LayoutParams chipLayoutParams() {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, dp(36));
        lp.rightMargin = dp(8);
        return lp;
    }

    private GradientDrawable makePillDrawable(int fill, int stroke, int strokePx) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setShape(GradientDrawable.RECTANGLE);
        drawable.setCornerRadius(dp(18));
        drawable.setColor(fill);
        drawable.setStroke(strokePx, stroke);
        return drawable;
    }

    private GradientDrawable makeCircleDrawable(int fill, int stroke, int strokePx) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setShape(GradientDrawable.OVAL);
        drawable.setColor(fill);
        drawable.setStroke(strokePx, stroke);
        return drawable;
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private static String formatSpeed(float speed) {
        if (Math.abs(speed - Math.round(speed)) < 0.01f) {
            return Math.round(speed) + "x";
        }
        return String.format(Locale.US, "%.2gx", speed);
    }

    private static String formatDuration(int ms) {
        int totalSeconds = Math.max(0, ms / 1000);
        int hours = totalSeconds / 3600;
        int minutes = (totalSeconds % 3600) / 60;
        int seconds = totalSeconds % 60;
        if (hours > 0) {
            return String.format(Locale.US, "%d:%02d:%02d", hours, minutes, seconds);
        }
        return String.format(Locale.US, "%d:%02d", minutes, seconds);
    }
}
