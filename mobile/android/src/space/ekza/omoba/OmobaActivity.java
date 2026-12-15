package space.ekza.omoba;

import android.app.NativeActivity;
import android.content.Intent;
import android.net.Uri;
import android.os.Looper;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.atomic.AtomicReference;

/** The game remains a NativeActivity. Only the platform owns the document picker and URI. */
public final class OmobaActivity extends NativeActivity {
    private static final int PICK_FACE = 0x0b0a;
    private final AtomicReference<CompletableFuture<Uri>> pending = new AtomicReference<>();

    // ---- Crash report export -------------------------------------------------------------
    // A silent exit leaves nothing the player can send. On the next start, the previous run's
    // Android exit record (API 30+), the game's own panic log and render-backend notes from
    // the private files folder, and this app's recent log are saved as one text file in
    // Downloads/Omoba. Nothing is uploaded. Failures here never block the game.
    private static final String REPORT_PREFS = "omoba_crash_report";
    private static final int MAX_SECTION = 256 * 1024;

    @Override protected void onCreate(android.os.Bundle state) {
        try {
            exportCrashReport();
        } catch (Throwable ignored) {
            // Diagnostics must never stop the game from starting.
        }
        super.onCreate(state);
    }

    private void exportCrashReport() throws Exception {
        android.content.SharedPreferences prefs = getSharedPreferences(REPORT_PREFS, MODE_PRIVATE);
        long lastExit = prefs.getLong("last_exit_ms", 0L);
        long lastPanic = prefs.getLong("last_panic_mtime", 0L);
        StringBuilder report = new StringBuilder();
        long newestExit = lastExit;
        boolean crashed = false;
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            android.app.ActivityManager manager =
                (android.app.ActivityManager) getSystemService(ACTIVITY_SERVICE);
            java.util.List<android.app.ApplicationExitInfo> exits =
                manager.getHistoricalProcessExitReasons(null, 0, 5);
            for (android.app.ApplicationExitInfo exit : exits) {
                if (exit.getTimestamp() <= lastExit) {
                    continue;
                }
                newestExit = Math.max(newestExit, exit.getTimestamp());
                int reason = exit.getReason();
                boolean failure = reason == android.app.ApplicationExitInfo.REASON_CRASH
                    || reason == android.app.ApplicationExitInfo.REASON_CRASH_NATIVE
                    || reason == android.app.ApplicationExitInfo.REASON_ANR
                    || reason == android.app.ApplicationExitInfo.REASON_INITIALIZATION_FAILURE
                    || reason == android.app.ApplicationExitInfo.REASON_LOW_MEMORY
                    || reason == android.app.ApplicationExitInfo.REASON_SIGNALED
                    || reason == android.app.ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE;
                if (!failure) {
                    continue;
                }
                crashed = true;
                report.append("== Android exit record ==\n").append(exit.toString()).append('\n');
                java.io.InputStream trace = null;
                try {
                    trace = exit.getTraceInputStream();
                } catch (Throwable ignored) {
                    trace = null;
                }
                if (trace != null) {
                    byte[] bytes = readLimited(trace, MAX_SECTION);
                    // Native crashes carry a binary tombstone; keep its readable strings.
                    report.append("-- trace --\n")
                        .append(reason == android.app.ApplicationExitInfo.REASON_CRASH_NATIVE
                            ? printableStrings(bytes) : new String(bytes, "UTF-8"))
                        .append('\n');
                }
            }
        }
        java.io.File files = getFilesDir();
        java.io.File panic = new java.io.File(files, "omoba-crash.log");
        long panicTime = panic.isFile() ? panic.lastModified() : 0L;
        if (panicTime > lastPanic) {
            crashed = true;
            report.append("== omoba-crash.log ==\n").append(readFileTail(panic)).append('\n');
        }
        if (!crashed) {
            prefs.edit().putLong("last_exit_ms", newestExit).apply();
            return;
        }
        java.io.File render = new java.io.File(files, "omoba-render.txt");
        if (render.isFile()) {
            report.append("== omoba-render.txt ==\n").append(readFileTail(render)).append('\n');
        }
        report.append("== logcat (this app) ==\n").append(appLog()).append('\n');
        StringBuilder head = new StringBuilder();
        head.append("Omoba crash report\n")
            .append("device: ").append(android.os.Build.MANUFACTURER).append(' ')
            .append(android.os.Build.MODEL).append(" (").append(android.os.Build.DEVICE).append(")\n")
            .append("android: ").append(android.os.Build.VERSION.RELEASE)
            .append(" API ").append(android.os.Build.VERSION.SDK_INT).append('\n')
            .append("hardware: ").append(android.os.Build.HARDWARE)
            .append(", board ").append(android.os.Build.BOARD).append('\n')
            .append("abis: ").append(java.util.Arrays.toString(android.os.Build.SUPPORTED_ABIS)).append('\n')
            .append("fingerprint: ").append(android.os.Build.FINGERPRINT).append("\n\n");
        String name = "omoba-crash-" + new java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.US)
            .format(new java.util.Date()) + ".txt";
        byte[] bytes = (head.toString() + report).getBytes("UTF-8");
        String where = saveReport(name, bytes);
        if (where == null) {
            // Nothing was written: keep the checkpoints so the next start tries again.
            return;
        }
        prefs.edit().putLong("last_exit_ms", newestExit).putLong("last_panic_mtime", panicTime).apply();
        boolean russian = "ru".equals(java.util.Locale.getDefault().getLanguage());
        android.widget.Toast.makeText(this,
            (russian ? "Отчёт о прошлом вылете сохранён: " : "Previous crash report saved: ") + where,
            android.widget.Toast.LENGTH_LONG).show();
    }

    private String saveReport(String name, byte[] bytes) {
        String where = null;
        // Always keep a copy in the app's own external folder.
        try {
            java.io.File dir = getExternalFilesDir(null);
            if (dir != null) {
                java.io.File copy = new java.io.File(dir, name);
                java.io.FileOutputStream out = new java.io.FileOutputStream(copy);
                try {
                    out.write(bytes);
                } finally {
                    out.close();
                }
                where = copy.getAbsolutePath();
            }
        } catch (Throwable ignored) {
            // Fall through to Downloads.
        }
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            try {
                android.content.ContentValues values = new android.content.ContentValues();
                values.put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, name);
                values.put(android.provider.MediaStore.MediaColumns.MIME_TYPE, "text/plain");
                values.put(android.provider.MediaStore.MediaColumns.RELATIVE_PATH, "Download/Omoba");
                Uri uri = getContentResolver().insert(
                    android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
                if (uri != null) {
                    java.io.OutputStream out = getContentResolver().openOutputStream(uri);
                    if (out != null) {
                        try {
                            out.write(bytes);
                        } finally {
                            out.close();
                        }
                        where = "Download/Omoba/" + name;
                    }
                }
            } catch (Throwable ignored) {
                // The private copy above remains.
            }
        }
        return where;
    }

    private static byte[] readLimited(InputStream input, int limit) throws IOException {
        try {
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            for (int count; (count = input.read(buf)) != -1 && output.size() < limit;) {
                output.write(buf, 0, Math.min(count, limit - output.size()));
            }
            return output.toByteArray();
        } finally {
            input.close();
        }
    }

    private static String readFileTail(java.io.File file) throws IOException {
        java.io.RandomAccessFile raf = new java.io.RandomAccessFile(file, "r");
        try {
            long start = Math.max(0L, raf.length() - MAX_SECTION);
            raf.seek(start);
            byte[] bytes = new byte[(int) (raf.length() - start)];
            raf.readFully(bytes);
            return new String(bytes, "UTF-8");
        } finally {
            raf.close();
        }
    }

    private static String printableStrings(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        StringBuilder run = new StringBuilder();
        for (byte b : bytes) {
            int c = b & 0xff;
            if (c >= 0x20 && c < 0x7f) {
                run.append((char) c);
            } else {
                if (run.length() >= 4) {
                    out.append(run).append('\n');
                }
                run.setLength(0);
            }
        }
        if (run.length() >= 4) {
            out.append(run).append('\n');
        }
        return out.toString();
    }

    // Since Android 4.1 an app reads only its own log lines, including the previous process's.
    private static String appLog() {
        try {
            Process process = Runtime.getRuntime().exec(
                new String[] {"logcat", "-d", "-v", "threadtime", "-t", "1500"});
            // Read everything, keep the newest MAX_SECTION bytes: the crash is at the end.
            byte[] bytes = readLimited(process.getInputStream(), 16 * MAX_SECTION);
            process.destroy();
            int start = Math.max(0, bytes.length - MAX_SECTION);
            return new String(bytes, start, bytes.length - start, "UTF-8");
        } catch (Throwable error) {
            return "logcat unavailable: " + error;
        }
    }

    // Called from the game's import worker. Only the picker launch runs on the UI thread.
    public Uri chooseFaceDocument() throws InterruptedException, ExecutionException {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            throw new IllegalStateException("Document picker requires a worker");
        }
        CompletableFuture<Uri> result = new CompletableFuture<>();
        if (!pending.compareAndSet(null, result)) {
            throw new IllegalStateException("Document picker already open");
        }
        try {
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed()) {
                    result.complete(null);
                    return;
                }
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE)
                    .setType("image/*")
                    .putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"image/png", "image/jpeg"});
                try {
                    startActivityForResult(intent, PICK_FACE);
                } catch (RuntimeException error) {
                    result.completeExceptionally(error);
                }
            });
            return result.get();
        } finally {
            pending.compareAndSet(result, null);
        }
    }

    @Override protected void onActivityResult(int request, int code, Intent data) {
        super.onActivityResult(request, code, data);
        CompletableFuture<Uri> result = pending.get();
        if (request == PICK_FACE && result != null) {
            if (code == RESULT_OK && (data == null || data.getData() == null)) {
                result.completeExceptionally(new IllegalStateException("Missing document URI"));
            } else {
                result.complete(code == RESULT_OK ? data.getData() : null);
            }
        }
    }

    @Override protected void onDestroy() {
        CompletableFuture<Uri> result = pending.getAndSet(null);
        if (result != null) {
            result.complete(null);
        }
        super.onDestroy();
    }

    // Called on the same worker. The temporary read grant is sufficient: the game stores a thumbnail.
    public byte[] readFaceDocument(Uri uri, int maxBytes) throws IOException {
        try (InputStream input = getContentResolver().openInputStream(uri)) {
            if (input == null) {
                throw new IOException("Could not open document");
            }
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            for (int count; (count = input.read(buf)) != -1;) {
                if (output.size() + count > maxBytes) {
                    throw new IOException("Image is too large");
                }
                output.write(buf, 0, count);
            }
            return output.toByteArray();
        }
    }
}
