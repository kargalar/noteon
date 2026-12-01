package com.kargalar.noteon;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.hardware.Camera;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Gravity;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.google.zxing.BinaryBitmap;
import com.google.zxing.NotFoundException;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.qrcode.QRCodeReader;
import com.google.zxing.common.HybridBinarizer;

import java.io.IOException;
import java.io.InputStream;
import java.util.Comparator;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;

@SuppressWarnings("deprecation")
public final class QrActivity extends Activity implements SurfaceHolder.Callback {
    private static final int CAMERA_PERMISSION = 31;
    private static final int OPEN_IMAGE = 32;
    private final ExecutorService decoder = Executors.newSingleThreadExecutor();
    private final AtomicBoolean decoding = new AtomicBoolean();
    private volatile SurfaceHolder surface;
    private HandlerThread cameraThread;
    private Handler cameraHandler;
    private Camera camera;
    private TextView hint;
    private volatile boolean resumed;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        cameraThread = new HandlerThread("Noteon QR camera");
        cameraThread.start();
        cameraHandler = new Handler(cameraThread.getLooper());
        FrameLayout layout = new FrameLayout(this);
        SurfaceView preview = new SurfaceView(this);
        preview.getHolder().addCallback(this);
        layout.addView(preview, new FrameLayout.LayoutParams(-1, -1));

        LinearLayout controls = new LinearLayout(this);
        controls.setOrientation(LinearLayout.VERTICAL);
        controls.setPadding(24, 18, 24, 18);
        controls.setBackgroundColor(0xe6171719);
        hint = new TextView(this);
        hint.setText("Point the camera at the Noteon QR code.");
        hint.setTextColor(0xffffffff);
        hint.setTextSize(16);
        controls.addView(hint);
        Button pick = new Button(this);
        pick.setText("Open QR image");
        pick.setOnClickListener(view -> openImage());
        controls.addView(pick);
        Button cancel = new Button(this);
        cancel.setText("Cancel");
        cancel.setOnClickListener(view -> finish());
        controls.addView(cancel);
        layout.addView(controls, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        setContentView(layout);

        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.CAMERA}, CAMERA_PERMISSION);
        }
    }

    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        startPreview();
    }

    @Override protected void onPause() {
        resumed = false;
        cameraHandler.post(this::stopPreview);
        super.onPause();
    }

    @Override protected void onDestroy() {
        decoder.shutdownNow();
        cameraHandler.post(this::stopPreview);
        cameraThread.quitSafely();
        super.onDestroy();
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request == CAMERA_PERMISSION) {
            if (results.length == 1 && results[0] == PackageManager.PERMISSION_GRANTED) {
                startPreview();
            } else {
                hint.setText("Camera permission is off. You can open an image of the QR code.");
            }
        }
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        surface = holder;
        startPreview();
    }
    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {}
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        surface = null;
        cameraHandler.post(this::stopPreview);
    }

    private void startPreview() {
        cameraHandler.post(this::openPreview);
    }

    private void openPreview() {
        SurfaceHolder preview = surface;
        if (!resumed || preview == null || camera != null
            || checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return;
        try {
            camera = Camera.open();
            if (camera == null) throw new IOException("Camera unavailable");
            Camera.Parameters parameters = camera.getParameters();
            var sizes = parameters.getSupportedPreviewSizes();
            sizes.stream().filter(size -> size.width <= 1280 && size.height <= 1280)
                .max(Comparator.comparingInt(size -> size.width * size.height))
                .ifPresent(size -> parameters.setPreviewSize(size.width, size.height));
            if (parameters.getSupportedFocusModes().contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                parameters.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            camera.setParameters(parameters);
            camera.setDisplayOrientation(90);
            camera.setPreviewDisplay(preview);
            Camera.Size size = camera.getParameters().getPreviewSize();
            camera.setPreviewCallback((frame, source) -> {
                if (frame == null || frame.length < size.width * size.height
                    || decoder.isShutdown() || !decoding.compareAndSet(false, true)) return;
                try {
                    decoder.execute(() -> {
                        try {
                            PlanarYUVLuminanceSource image = new PlanarYUVLuminanceSource(frame,
                                size.width, size.height, 0, 0, size.width, size.height, false);
                            decoded(new BinaryBitmap(new HybridBinarizer(image)), false);
                        } catch (RuntimeException frameError) {
                            // Ignore a malformed camera frame and keep scanning.
                        } finally {
                            decoding.set(false);
                        }
                    });
                } catch (RejectedExecutionException closing) {
                    decoding.set(false);
                }
            });
            camera.startPreview();
        } catch (RuntimeException | IOException error) {
            stopPreview();
            runOnUiThread(() -> hint.setText("Camera unavailable. Open an image of the Noteon QR code."));
        }
    }

    private void stopPreview() {
        if (camera != null) {
            camera.setPreviewCallback(null);
            camera.release();
            camera = null;
        }
    }

    private void openImage() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("image/*");
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        startActivityForResult(intent, OPEN_IMAGE);
    }

    @Override protected void onActivityResult(int request, int result, Intent intent) {
        super.onActivityResult(request, result, intent);
        if (request == OPEN_IMAGE && result == RESULT_OK && intent != null && intent.getData() != null) {
            Uri uri = intent.getData();
            decoder.execute(() -> decodeImage(uri));
        }
    }

    private void decodeImage(Uri uri) {
        try {
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inJustDecodeBounds = true;
            try (InputStream stream = getContentResolver().openInputStream(uri)) {
                BitmapFactory.decodeStream(stream, null, options);
            }
            options.inSampleSize = 1;
            while (Math.max(options.outWidth, options.outHeight) / options.inSampleSize > 2048) {
                options.inSampleSize *= 2;
            }
            options.inJustDecodeBounds = false;
            try (InputStream stream = getContentResolver().openInputStream(uri)) {
                Bitmap image = BitmapFactory.decodeStream(stream, null, options);
                if (image == null) throw new IOException("Image unavailable");
                int width = image.getWidth();
                int height = image.getHeight();
                int[] pixels = new int[width * height];
                image.getPixels(pixels, 0, width, 0, 0, width, height);
                image.recycle();
                decoded(new BinaryBitmap(new HybridBinarizer(new RGBLuminanceSource(width, height, pixels))), true);
            }
        } catch (IOException | RuntimeException error) {
            badImage();
        }
    }

    private void badImage() {
        runOnUiThread(() -> Toast.makeText(this, "Could not read a Noteon QR code in this image.", Toast.LENGTH_SHORT).show());
    }

    private void decoded(BinaryBitmap image, boolean manual) {
        try {
            String text = new QRCodeReader().decode(image).getText().trim();
            if (text.startsWith("noteon-pair-v1:") && text.length() <= 512) {
                runOnUiThread(() -> {
                    if (!isFinishing()) {
                        setResult(RESULT_OK, new Intent().putExtra("code", text));
                        finish();
                    }
                });
            } else if (manual) {
                badImage();
            }
        } catch (NotFoundException | com.google.zxing.ChecksumException | com.google.zxing.FormatException error) {
            if (manual) badImage();
        }
    }
}
