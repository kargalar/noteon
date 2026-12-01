package com.kargalar.noteon;

import android.app.Activity;
import android.app.Dialog;
import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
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
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.MediaController;
import android.widget.Toast;
import android.widget.VideoView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.UUID;
import java.util.stream.Stream;

public final class NoteonActivity extends NativeActivity {
    static { System.loadLibrary("noteon"); }

    private static final int PICK_DOCUMENT = 20;
    private static final int CREATE_DOCUMENT = 21;
    private static final int SCAN_QR = 22;

    private final Map<String, Uri> exportDocuments = new HashMap<>();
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

    @Override protected void onDestroy() {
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
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension.toLowerCase(Locale.ROOT));
        if (type != null) return type;
        return switch (extension.toLowerCase(Locale.ROOT)) {
            case "md", "markdown", "txt" -> "text/plain";
            default -> "application/octet-stream";
        };
    }

    public void playVideo(String path) {
        runOnUiThread(() -> {
            Dialog dialog = new Dialog(this);
            LinearLayout content = new LinearLayout(this);
            content.setOrientation(LinearLayout.VERTICAL);
            VideoView video = new VideoView(this);
            content.addView(video, new LinearLayout.LayoutParams(-1, 0, 1.0f));
            Button external = new Button(this);
            external.setText("Open in another player");
            external.setOnClickListener(view -> {
                dialog.dismiss();
                openFile(path);
            });
            content.addView(external, new LinearLayout.LayoutParams(-1, -2));
            dialog.setContentView(content);
            if (dialog.getWindow() != null) dialog.getWindow().setLayout(-1, -1);
            MediaController controller = new MediaController(this);
            controller.setAnchorView(video);
            video.setMediaController(controller);
            video.setOnErrorListener((player, what, extra) -> {
                toast("This video can be opened with another player.");
                return true;
            });
            dialog.setOnDismissListener(unused -> video.stopPlayback());
            dialog.show();
            video.setVideoPath(path);
            video.start();
        });
    }

    public void openUrl(String text) {
        Uri uri = Uri.parse(text);
        if ("https".equals(uri.getScheme()) || "http".equals(uri.getScheme()) || "mailto".equals(uri.getScheme())) {
            runOnUiThread(() -> openIntent(new Intent(Intent.ACTION_VIEW, uri)));
        }
    }

    public void openFile(String path) {
        runOnUiThread(() -> {
            File file = new File(path);
            if (!file.isFile()) {
                toast("This file is unavailable on this device.");
                return;
            }
            String name = file.getName();
            int dot = name.lastIndexOf('.');
            Uri uri = AttachmentProvider.uri(file);
            Intent intent = new Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime(name.substring(dot + 1)));
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            openIntent(intent);
        });
    }

    private void openIntent(Intent intent) {
        try {
            startActivity(intent);
        } catch (RuntimeException error) {
            toast("No installed app can open this item.");
        }
    }

    private void toast(String message) {
        runOnUiThread(() -> Toast.makeText(this, message, Toast.LENGTH_LONG).show());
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
