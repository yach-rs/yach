package me.yach.mobile;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;

/** Holds the document grant while the selected image is read. */
public final class PickerActivity extends Activity {
    private static final int REQUEST = 1;
    private static final int LIMIT = 4 * 1024 * 1024;
    private static long nextId;
    private static Slot pending;

    public static final class TooLarge extends Exception { }
    public static final class NotImage extends Exception { }

    private static final class Slot {
        final long id;
        final CountDownLatch done = new CountDownLatch(1);
        Object[] result;
        Exception error;

        Slot(long id) { this.id = id; }
    }

    private static synchronized void complete(Slot slot, Object[] result, Exception error) {
        if (pending != slot) return;
        pending = null;
        slot.result = result;
        slot.error = error;
        slot.done.countDown();
    }

    /** Called only from a background thread. */
    public static Object[] pick(Activity host) throws Exception {
        Slot slot;
        synchronized (PickerActivity.class) {
            if (pending != null) complete(pending, null, null);
            slot = new Slot(++nextId);
            pending = slot;
        }
        try {
            Intent intent = new Intent(host, PickerActivity.class);
            intent.putExtra("request_id", slot.id);
            host.startActivity(intent);
        } catch (Exception error) {
            complete(slot, null, error);
        }
        try {
            slot.done.await();
        } catch (InterruptedException error) {
            complete(slot, null, error);
            Thread.currentThread().interrupt();
            throw error;
        }
        if (slot.error != null) throw slot.error;
        return slot.result;
    }

    private Slot slot() {
        synchronized (PickerActivity.class) {
            long id = getIntent().getLongExtra("request_id", 0);
            return pending != null && pending.id == id ? pending : null;
        }
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        Slot slot = slot();
        if (slot == null) { finish(); return; }
        if (state != null) return;
        try {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("image/*");
            startActivityForResult(intent, REQUEST);
        } catch (Exception error) {
            complete(slot, null, error);
            finish();
        }
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != REQUEST) return;
        Slot slot = slot();
        if (slot == null) { finish(); return; }
        if (result != RESULT_OK || data == null || data.getData() == null) {
            complete(slot, null, null);
            finish();
            return;
        }
        Uri uri = data.getData();
        new Thread(() -> {
            try {
                complete(slot, readImage(uri), null);
            } catch (Exception error) {
                complete(slot, null, error);
            } finally {
                runOnUiThread(this::finish);
            }
        }).start();
    }

    @Override protected void onDestroy() {
        if (isFinishing()) {
            Slot slot = slot();
            if (slot != null) complete(slot, null, new IOException());
        }
        super.onDestroy();
    }

    private Object[] readImage(Uri uri) throws Exception {
        String mime = getContentResolver().getType(uri);
        if (mime == null || !mime.toLowerCase(Locale.ROOT).startsWith("image/")) throw new NotImage();
        String name = null;
        try (Cursor cursor = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) name = cursor.getString(0);
        }
        if (name == null || name.isEmpty()) name = "image";
        try (InputStream stream = getContentResolver().openInputStream(uri);
             ByteArrayOutputStream bytes = new ByteArrayOutputStream()) {
            if (stream == null) throw new IOException();
            byte[] buffer = new byte[8192];
            int count;
            while ((count = stream.read(buffer)) != -1) {
                if (count > LIMIT - bytes.size()) throw new TooLarge();
                bytes.write(buffer, 0, count);
            }
            return new Object[]{name, mime, bytes.toByteArray()};
        }
    }
}
