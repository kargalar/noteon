package com.kargalar.noteon;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;

public final class AttachmentProvider extends ContentProvider {
    static Uri uri(File file) {
        return new Uri.Builder().scheme("content").authority("com.kargalar.noteon.attachments")
            .appendQueryParameter("file", file.getAbsolutePath()).build();
    }

    @Override public boolean onCreate() { return true; }

    private File file(Uri uri) throws FileNotFoundException {
        String path = uri.getQueryParameter("file");
        if (path == null || getContext() == null) throw new FileNotFoundException();
        try {
            File root = new File(getContext().getFilesDir(), "workspace/attachments").getCanonicalFile();
            File selected = new File(path).getCanonicalFile();
            if (selected.isFile() && selected.getPath().startsWith(root.getPath() + File.separator)) return selected;
        } catch (IOException ignored) {
        }
        throw new FileNotFoundException();
    }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new FileNotFoundException();
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public String getType(Uri uri) {
        try {
            String name = file(uri).getName();
            int dot = name.lastIndexOf('.');
            return NoteonActivity.mime(dot >= 0 ? name.substring(dot + 1) : "");
        } catch (FileNotFoundException error) {
            return null;
        }
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String sort) {
        try {
            File file = file(uri);
            String[] columns = projection != null ? projection : new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            MatrixCursor cursor = new MatrixCursor(columns);
            var row = cursor.newRow();
            for (String column : columns) {
                if (column.equals(OpenableColumns.DISPLAY_NAME)) row.add(file.getName());
                else if (column.equals(OpenableColumns.SIZE)) row.add(file.length());
                else row.add(null);
            }
            return cursor;
        } catch (FileNotFoundException error) {
            return null;
        }
    }

    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String selection, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri uri, String selection, String[] args) { throw new UnsupportedOperationException(); }
}
