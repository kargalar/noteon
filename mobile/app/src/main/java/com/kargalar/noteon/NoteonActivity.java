package com.kargalar.noteon;

import android.app.Activity;
import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.media.MediaMetadataRetriever;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputContentInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.MimeTypeMap;
import android.widget.FrameLayout;
import android.widget.Toast;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.stream.Stream;

public final class NoteonActivity extends NativeActivity {
    static { System.loadLibrary("noteon"); }

    private static final int PICK_DOCUMENT = 20;
    private static final int CREATE_DOCUMENT = 21;
    private static final int SCAN_QR = 22;

    private final Map<String, Uri> exportDocuments = new HashMap<>();
    private final Set<String> pendingVideoPreviews = ConcurrentHashMap.newKeySet();
    private final ExecutorService videoPreviewExecutor = Executors.newFixedThreadPool(2, runnable -> {
        Thread thread = new Thread(runnable, "Noteon video preview");
        thread.setDaemon(true);
        return thread;
    });
    private KeyboardView keyboard;
    private OnBackInvokedCallback backCallback;
    private boolean imeVisible;
    private int previousTopInset = -1;
    private int previousBottomInset = -1;
    private int previousLeftInset = -1;
    private int previousRightInset = -1;

    private native void nativeState(boolean active);
    private native void nativeInsets(int left, int top, int right, int bottom, boolean dismissed);
    private native void nativeInput(int kind, String text);
    private native void nativeQr(String code);
    private native void nativeFile(String path);
    private native long nativeMediaTarget();
    private native void nativeMedia(long target, String path);
    private native void nativeVideoPreview(String sourcePath, String thumbPath, long durationMs, int width, int height);

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        FrameLayout overlay = new FrameLayout(this);
        keyboard = new KeyboardView();
        overlay.addView(keyboard, new FrameLayout.LayoutParams(1, 1));
        addContentView(overlay, new FrameLayout.LayoutParams(-1, -1));
        overlay.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        overlay.getViewTreeObserver().addOnGlobalLayoutListener(this::reportInsets);
        overlay.setOnApplyWindowInsetsListener((view, insets) -> {
            applyInsets(insets);
            return insets;
        });
        overlay.requestApplyInsets();
        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = this::handleBack;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
        }
    }

    @Override protected void onResume() {
        super.onResume();
        nativeState(true);
    }

    @Override protected void onPause() {
        nativeState(false);
        super.onPause();
    }

    public void setBackgroundSync(boolean paired) {
        try {
            BackgroundSyncJob.schedule(this, paired);
        } catch (RuntimeException error) {
            android.util.Log.w("Noteon", "Could not configure background sync.", error);
        }
    }

    @Override protected void onDestroy() {
        videoPreviewExecutor.shutdownNow();
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        nativeFile(null);
        super.onDestroy();
    }

    private void reportInsets() {
        WindowInsets insets = keyboard.getRootWindowInsets();
        if (insets != null) applyInsets(insets);
    }

    private void applyInsets(WindowInsets insets) {
        boolean wasVisible = imeVisible;
        int left;
        int top;
        int right;
        int bottom;
        if (Build.VERSION.SDK_INT >= 30) {
            var bounds = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
            left = bounds.left;
            top = bounds.top;
            right = bounds.right;
            bottom = bounds.bottom;
            imeVisible = insets.isVisible(WindowInsets.Type.ime());
        } else {
            left = insets.getSystemWindowInsetLeft();
            top = insets.getSystemWindowInsetTop();
            right = insets.getSystemWindowInsetRight();
            bottom = insets.getSystemWindowInsetBottom();
            imeVisible = bottom > insets.getStableInsetBottom();
        }
        if (left != previousLeftInset || top != previousTopInset
            || right != previousRightInset || bottom != previousBottomInset || wasVisible != imeVisible) {
            previousLeftInset = left;
            previousTopInset = top;
            previousRightInset = right;
            previousBottomInset = bottom;
            nativeInsets(left, top, right, bottom, wasVisible && !imeVisible);
        }
    }

    public void setKeyboard(boolean visible) {
        runOnUiThread(() -> {
            InputMethodManager manager = getSystemService(InputMethodManager.class);
            if (visible) {
                keyboard.requestFocus();
                manager.showSoftInput(keyboard, InputMethodManager.SHOW_IMPLICIT);
            } else {
                manager.hideSoftInputFromWindow(keyboard.getWindowToken(), 0);
                keyboard.clearFocus();
            }
        });
    }

    @Override public void onBackPressed() {
        handleBack();
    }

    private void handleBack() {
        if (imeVisible) {
            setKeyboard(false);
        } else {
            nativeInput(5, null);
        }
    }

    public void finishNoteon() {
        runOnUiThread(this::finish);
    }

    public void copyText(String text) {
        runOnUiThread(() -> getSystemService(ClipboardManager.class)
            .setPrimaryClip(ClipData.newPlainText("Noteon", text)));
    }

    public void scanQr() {
        runOnUiThread(() -> startActivityForResult(new Intent(this, QrActivity.class), SCAN_QR));
    }

    public void chooseImage() {
        runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT >= 33) {
                try {
                    startActivityForResult(new Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*"), PICK_DOCUMENT);
                    return;
                } catch (android.content.ActivityNotFoundException ignored) {
                    // Fall back to the document picker on devices without a photo picker.
                }
            }
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("image/*");
            try {
                startActivityForResult(intent, PICK_DOCUMENT);
            } catch (RuntimeException error) {
                nativeFile(null);
                toast("No image picker is available.");
            }
        });
    }

    public void chooseFile(boolean save, String extensions, String title) {
        runOnUiThread(() -> {
            Intent intent = new Intent(save ? Intent.ACTION_CREATE_DOCUMENT : Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            String[] types = Stream.of(extensions.split(",")).filter(ext -> !ext.isEmpty())
                .map(NoteonActivity::mime).distinct().toArray(String[]::new);
            if (types.length == 1) {
                intent.setType(types[0]);
            } else {
                intent.setType("*/*");
                if (types.length > 1) intent.putExtra(Intent.EXTRA_MIME_TYPES, types);
            }
            if (save) intent.putExtra(Intent.EXTRA_TITLE, title);
            try {
                startActivityForResult(intent, save ? CREATE_DOCUMENT : PICK_DOCUMENT);
            } catch (RuntimeException error) {
                nativeFile(null);
                toast("No document picker is available.");
            }
        });
    }

    @Override protected void onActivityResult(int request, int result, Intent intent) {
        super.onActivityResult(request, result, intent);
        if (request == SCAN_QR) {
            if (result == Activity.RESULT_OK && intent != null) {
                String code = intent.getStringExtra("code");
                if (code != null) nativeQr(code);
            }
            return;
        }
        if (request != PICK_DOCUMENT && request != CREATE_DOCUMENT) return;
        if (result != Activity.RESULT_OK || intent == null || intent.getData() == null) {
            nativeFile(null);
            return;
        }
        Uri uri = intent.getData();
        if (request == CREATE_DOCUMENT) {
            File staging = new File(getCacheDir(), "export-" + UUID.randomUUID());
            synchronized (exportDocuments) {
                exportDocuments.put(staging.getAbsolutePath(), uri);
            }
            nativeFile(staging.getAbsolutePath());
        } else {
            new Thread(() -> importDocument(uri), "Noteon file import").start();
        }
    }

    private void importDocument(Uri uri) {
        try {
            nativeFile(stageDocument(uri, null).getAbsolutePath());
        } catch (IOException | RuntimeException error) {
            nativeFile(null);
            toast("Could not open this document.");
        }
    }

    private File stageDocument(Uri uri, String extension) throws IOException {
        File root = new File(getCacheDir(), "imports");
        File folder = new File(root, UUID.randomUUID().toString());
        File picked = null;
        try {
            if (!folder.mkdirs()) throw new IOException("Unable to stage document");
            String name = null;
            try (var rows = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
                if (rows != null && rows.moveToFirst()) name = rows.getString(0);
            }
            if (name == null) name = "attachment";
            name = name.replaceAll("[\\\\/\\p{Cntrl}]", "_");
            if (name.equals(".") || name.equals("..") || name.isEmpty()) name = "attachment";
            if (name.length() > 100) {
                int suffix = name.lastIndexOf('.');
                name = name.substring(0, 80) + (suffix > 80 && name.length() - suffix <= 16 ? name.substring(suffix) : "");
            }
            if (name.indexOf('.') < 0 && extension != null) name += "." + extension;
            picked = new File(folder, name);
            try (InputStream input = getContentResolver().openInputStream(uri);
                 FileOutputStream output = new FileOutputStream(picked)) {
                if (input == null) throw new IOException("Cannot read document");
                transfer(input, output);
            }
            return picked;
        } catch (IOException | RuntimeException error) {
            if (picked != null) clearImport(picked.getAbsolutePath());
            folder.delete();
            throw error;
        }
    }

    private boolean pasteMedia(Uri uri, String type, Runnable finished) {
        if (uri == null || !"content".equals(uri.getScheme()) || type == null
            || !(type.startsWith("image/") || type.startsWith("video/"))) return false;
        long target = nativeMediaTarget();
        String extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
        if (target == 0 || extension == null) return false;
        new Thread(() -> {
            try {
                nativeMedia(target, stageDocument(uri, extension).getAbsolutePath());
            } catch (IOException | RuntimeException error) {
                toast("Could not paste this media file.");
            } finally {
                finished.run();
            }
        }, "Noteon clipboard media").start();
        return true;
    }

    public void clearImport(String path) {
        File file = new File(path);
        File parent = file.getParentFile();
        if (parent != null && new File(getCacheDir(), "imports").equals(parent.getParentFile())) {
            file.delete();
            parent.delete();
        }
    }

    public boolean finishExport(String path) {
        Uri destination;
        synchronized (exportDocuments) {
            destination = exportDocuments.remove(path);
        }
        if (destination == null) return false;
        File file = new File(path);
        try (InputStream input = new FileInputStream(file);
             OutputStream output = getContentResolver().openOutputStream(destination, "wt")) {
            if (output == null) return false;
            transfer(input, output);
            return true;
        } catch (IOException | RuntimeException error) {
            return false;
        } finally {
            file.delete();
        }
    }

    private static void transfer(InputStream input, OutputStream output) throws IOException {
        byte[] bytes = new byte[32768];
        int length;
        while ((length = input.read(bytes)) != -1) output.write(bytes, 0, length);
    }

    static String mime(String extension) {
        if (extension == null || extension.isEmpty()) return "application/octet-stream";
        String lower = extension.toLowerCase(Locale.ROOT);
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(lower);
        if (type != null) return type;
        return switch (lower) {
            case "md", "markdown", "txt" -> "text/plain";
            case "webp" -> "image/webp";
            case "mkv" -> "video/x-matroska";
            case "webm" -> "video/webm";
            case "mov" -> "video/quicktime";
            case "m4v" -> "video/x-m4v";
            case "avi" -> "video/x-msvideo";
            case "wmv" -> "video/x-ms-wmv";
            default -> "application/octet-stream";
        };
    }

    public void extractVideoPreview(String path) {
        if (path == null || path.isEmpty() || !pendingVideoPreviews.add(path)) return;
        try {
            videoPreviewExecutor.execute(() -> {
                String thumbPath = "";
                long durationMs = -1;
                int width = 0;
                int height = 0;
                MediaMetadataRetriever retriever = null;
                try {
                    File source = new File(path);
                    if (source.isFile()) {
                        File cacheDir = new File(getCacheDir(), "video-thumbs");
                        if (!cacheDir.exists()) cacheDir.mkdirs();
                        String key = sha256Hex(source.getAbsolutePath() + ":" + source.length() + ":" + source.lastModified());
                        File thumbFile = new File(cacheDir, key + ".jpg");

                        retriever = new MediaMetadataRetriever();
                        retriever.setDataSource(source.getAbsolutePath());

                        durationMs = parseLongOrDefault(retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION), -1L);
                        width = parseIntOrDefault(retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH), 0);
                        height = parseIntOrDefault(retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT), 0);
                        int rotation = parseIntOrDefault(retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION), 0);
                        if ((rotation == 90 || rotation == 270) && width > 0 && height > 0) {
                            int tmp = width;
                            width = height;
                            height = tmp;
                        }

                        if (!thumbFile.isFile()) {
                            long timeUs = durationMs > 1500 ? Math.min(durationMs * 1000L / 4L, 2_000_000L) : 0L;
                            Bitmap frame = null;
                            if (Build.VERSION.SDK_INT >= 27) {
                                frame = retriever.getScaledFrameAtTime(
                                    timeUs, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, 960, 960);
                                if (frame == null && timeUs > 0) {
                                    frame = retriever.getScaledFrameAtTime(
                                        0L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, 960, 960);
                                }
                            } else {
                                Bitmap raw = retriever.getFrameAtTime(timeUs, MediaMetadataRetriever.OPTION_CLOSEST_SYNC);
                                if (raw == null && timeUs > 0) {
                                    raw = retriever.getFrameAtTime(0L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC);
                                }
                                if (raw != null) {
                                    frame = scaleDownBitmap(raw, 960);
                                    if (frame != raw) raw.recycle();
                                }
                            }
                            if (frame != null) {
                                File tempFile = new File(cacheDir, key + ".tmp");
                                try (FileOutputStream out = new FileOutputStream(tempFile)) {
                                    if (frame.compress(Bitmap.CompressFormat.JPEG, 85, out)) {
                                        if (tempFile.renameTo(thumbFile) || thumbFile.isFile()) {
                                            thumbPath = thumbFile.getAbsolutePath();
                                        }
                                    }
                                } finally {
                                    if (tempFile.exists()) tempFile.delete();
                                    frame.recycle();
                                }
                            }
                        } else {
                            thumbPath = thumbFile.getAbsolutePath();
                        }
                    }
                } catch (RuntimeException | IOException ignored) {
                    thumbPath = "";
                } finally {
                    if (retriever != null) {
                        try {
                            retriever.release();
                        } catch (Exception ignored) {
                        }
                    }
                    pendingVideoPreviews.remove(path);
                }
                nativeVideoPreview(path, thumbPath, durationMs, width, height);
            });
        } catch (RuntimeException rejected) {
            pendingVideoPreviews.remove(path);
            nativeVideoPreview(path, "", -1L, 0, 0);
        }
    }

    private static Bitmap scaleDownBitmap(Bitmap bitmap, int maxDim) {
        int w = bitmap.getWidth();
        int h = bitmap.getHeight();
        if (w <= maxDim && h <= maxDim) return bitmap;
        float ratio = Math.min((float) maxDim / w, (float) maxDim / h);
        return Bitmap.createScaledBitmap(bitmap, Math.max(1, Math.round(w * ratio)), Math.max(1, Math.round(h * ratio)), true);
    }

    private static long parseLongOrDefault(String value, long fallback) {
        if (value == null) return fallback;
        try {
            return Long.parseLong(value.trim());
        } catch (NumberFormatException ignored) {
            return fallback;
        }
    }

    private static int parseIntOrDefault(String value, int fallback) {
        if (value == null) return fallback;
        try {
            return Integer.parseInt(value.trim());
        } catch (NumberFormatException ignored) {
            return fallback;
        }
    }

    private static String sha256Hex(String input) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(input.getBytes(StandardCharsets.UTF_8));
            StringBuilder hex = new StringBuilder(digest.length * 2);
            for (byte b : digest) {
                hex.append(Character.forDigit((b >> 4) & 0xF, 16));
                hex.append(Character.forDigit(b & 0xF, 16));
            }
            return hex.toString();
        } catch (NoSuchAlgorithmException error) {
            return Integer.toHexString(input.hashCode());
        }
    }

    public void openMediaViewer(String[] paths, int[] kinds, int startIndex) {
        if (paths == null || paths.length == 0) return;
        runOnUiThread(() -> {
            Intent intent = new Intent(this, MediaViewerActivity.class);
            intent.putExtra(MediaViewerActivity.EXTRA_PATHS, paths);
            intent.putExtra(MediaViewerActivity.EXTRA_KINDS, kinds);
            intent.putExtra(MediaViewerActivity.EXTRA_INDEX, Math.max(0, Math.min(startIndex, paths.length - 1)));
            startActivity(intent);
        });
    }

    public void playVideo(String path) {
        openMediaViewer(new String[]{path}, new int[]{1}, 0);
    }

    public void openUrl(String text) {
        Uri uri = Uri.parse(text);
        if ("https".equals(uri.getScheme()) || "http".equals(uri.getScheme()) || "mailto".equals(uri.getScheme())) {
            runOnUiThread(() -> openIntent(this, new Intent(Intent.ACTION_VIEW, uri)));
        }
    }

    public void openFile(String path) {
        runOnUiThread(() -> openFileExternal(this, path));
    }

    public void shareFile(String path) {
        runOnUiThread(() -> shareFile(this, path));
    }

    static void openFileExternal(Context context, String path) {
        File file = new File(path);
        if (!file.isFile()) {
            toast(context, "This file is unavailable on this device.");
            return;
        }
        String name = file.getName();
        int dot = name.lastIndexOf('.');
        String ext = dot >= 0 ? name.substring(dot + 1) : "";
        Uri uri = AttachmentProvider.uri(file);
        Intent intent = new Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime(ext));
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        openIntent(context, intent);
    }

    static void shareFile(Context context, String path) {
        File file = new File(path);
        if (!file.isFile()) {
            toast(context, "This file is unavailable on this device.");
            return;
        }
        String name = file.getName();
        int dot = name.lastIndexOf('.');
        String ext = dot >= 0 ? name.substring(dot + 1) : "";
        String mimeType = mime(ext);
        Uri uri = AttachmentProvider.uri(file);
        Intent send = new Intent(Intent.ACTION_SEND);
        send.setType(mimeType);
        send.putExtra(Intent.EXTRA_STREAM, uri);
        send.setClipData(ClipData.newUri(context.getContentResolver(), name, uri));
        send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        openIntent(context, Intent.createChooser(send, name));
    }

    private static void openIntent(Context context, Intent intent) {
        try {
            if (!(context instanceof Activity)) {
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            }
            context.startActivity(intent);
        } catch (RuntimeException error) {
            toast(context, "No installed app can open this item.");
        }
    }

    private void toast(String message) {
        toast(this, message);
    }

    private static void toast(Context context, String message) {
        android.os.Handler handler = new android.os.Handler(context.getMainLooper());
        handler.post(() -> Toast.makeText(context, message, Toast.LENGTH_LONG).show());
    }

    private final class KeyboardView extends View {
        KeyboardView() {
            super(NoteonActivity.this);
            setFocusable(true);
            setFocusableInTouchMode(true);
        }

        @Override public boolean onCheckIsTextEditor() { return true; }

        @Override public InputConnection onCreateInputConnection(EditorInfo info) {
            info.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES;
            info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_ACTION_NONE;
            if (Build.VERSION.SDK_INT >= 25) info.contentMimeTypes = new String[]{"image/*", "video/*"};
            info.initialSelStart = 0;
            info.initialSelEnd = 0;
            return new BaseInputConnection(this, false) {
                private boolean composing;

                @Override public boolean setComposingText(CharSequence text, int position) {
                    if (!composing) nativeInput(9, null);
                    composing = true;
                    nativeInput(1, text.toString());
                    return super.setComposingText(text, position);
                }

                @Override public boolean commitText(CharSequence text, int position) {
                    if (text.toString().equals("\n")) {
                        finishComposingText();
                        nativeInput(4, null);
                    } else {
                        nativeInput(composing ? 2 : 0, text.toString());
                        composing = false;
                    }
                    getEditable().clear();
                    return true;
                }

                @Override public boolean finishComposingText() {
                    if (composing) {
                        nativeInput(2, getEditable().toString());
                        composing = false;
                    }
                    getEditable().clear();
                    return true;
                }

                @Override public boolean deleteSurroundingText(int before, int after) {
                    if (composing) return super.deleteSurroundingText(before, after);
                    for (int index = 0; index < Math.min(before, 256); index++) nativeInput(3, null);
                    for (int index = 0; index < Math.min(after, 256); index++) nativeInput(11, null);
                    return true;
                }

                @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                    return deleteSurroundingText(before, after);
                }

                @Override public boolean sendKeyEvent(KeyEvent event) {
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        switch (event.getKeyCode()) {
                            case KeyEvent.KEYCODE_DEL -> nativeInput(3, null);
                            case KeyEvent.KEYCODE_FORWARD_DEL -> nativeInput(11, null);
                            case KeyEvent.KEYCODE_ENTER -> { finishComposingText(); nativeInput(4, null); }
                            default -> {
                                int character = event.getUnicodeChar();
                                if (character != 0) nativeInput(0, new String(Character.toChars(character)));
                            }
                        }
                    }
                    return true;
                }

                @Override public boolean performContextMenuAction(int id) {
                    if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
                        ClipData clipboard = getSystemService(ClipboardManager.class).getPrimaryClip();
                        if (clipboard != null && clipboard.getItemCount() != 0) {
                            ClipData.Item item = clipboard.getItemAt(0);
                            Uri uri = item.getUri();
                            String type = uri == null ? null : getContentResolver().getType(uri);
                            if (id == android.R.id.pasteAsPlainText || item.getText() != null
                                || !pasteMedia(uri, type, () -> {})) {
                                CharSequence text = item.coerceToText(NoteonActivity.this);
                                if (text != null) nativeInput(6, text.toString());
                            }
                        }
                        return true;
                    }
                    if (id == android.R.id.copy || id == android.R.id.cut) {
                        nativeInput(id == android.R.id.copy ? 7 : 8, null);
                        return true;
                    }
                    return false;
                }

                @Override public boolean commitContent(InputContentInfo content, int flags, Bundle options) {
                    if (Build.VERSION.SDK_INT < 25 || content == null) return false;
                    var description = content.getDescription();
                    String type = description.getMimeTypeCount() == 0 ? null : description.getMimeType(0);
                    boolean grant = (flags & InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0;
                    try {
                        if (grant) content.requestPermission();
                        if (pasteMedia(content.getContentUri(), type, () -> {
                            if (grant) content.releasePermission();
                        })) return true;
                        if (grant) content.releasePermission();
                    } catch (RuntimeException ignored) {
                        return false;
                    }
                    return false;
                }
            };
        }
    }
}
