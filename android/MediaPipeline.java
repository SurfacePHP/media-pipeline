package dev.surfacephp.plugins.media;

import android.app.Activity;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.ImageDecoder;
import android.media.MediaMetadataRetriever;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import androidx.media3.common.MediaItem;
import androidx.media3.common.MimeTypes;
import androidx.media3.effect.Presentation;
import androidx.media3.transformer.*;
import dev.surfacephp.app.SurfacePlugin;
import java.io.*;
import java.nio.file.Files;
import java.nio.file.StandardOpenOption;
import java.util.Collections;
import java.util.function.Consumer;
import org.json.JSONException;
import org.json.JSONObject;

public final class MediaPipeline implements SurfacePlugin {
    private final Handler main = new Handler(Looper.getMainLooper());
    private Job active;
    private boolean destroyed;

    @Override public void onHostDestroyed() {
        destroyed = true;
        if (active != null) active.cancel("cancelled");
    }

    private static JSONObject result(File output, String error) {
        try {
            if (error != null) return new JSONObject().put("ok", false).put("error", error);
            return new JSONObject().put("ok", true).put("value", new JSONObject()
                    .put("path", output.getPath()).put("bytes", output.length())
                    .put("mime", output.getName().endsWith(".jpg") ? "image/jpeg" : "video/mp4"));
        } catch (JSONException impossible) {
            throw new AssertionError(impossible);
        }
    }

    @Override public void call(Activity host, String op, JSONObject args, Consumer<JSONObject> done) {
        if (destroyed) { done.accept(result(null, "cancelled")); return; }
        if (active != null) { done.accept(result(null, "busy")); return; }
        boolean photo = "photo".equals(op);
        try {
            if (!(args.opt("path") instanceof String) || !new File(args.getString("path")).isAbsolute()
                    || (photo && (!(args.opt("maxEdge") instanceof Integer) || !(args.opt("quality") instanceof Integer)))
                    || (!photo && !(args.opt("resolution") instanceof Integer))) throw new IOException();
            File input = new File(args.getString("path")).getCanonicalFile();
            boolean allowed = false;
            for (File root : new File[]{host.getFilesDir(), host.getCacheDir(), host.getNoBackupFilesDir()}) {
                if (input.getPath().startsWith(root.getCanonicalPath() + "/")) allowed = true;
            }
            if (!allowed || !input.isFile() || (!photo && !"video".equals(op))) throw new IOException();
            Context context = host.getApplicationContext();
            File output = File.createTempFile("surface-media-", photo ? ".jpg" : ".mp4", context.getCacheDir());
            Job job = new Job(output, done);
            active = job;
            main.postDelayed(job.timeout, 240000);
            job.worker = new Thread(() -> {
                try {
                    if (photo) job.photo(input, args.getInt("maxEdge"), args.getInt("quality"));
                    else job.video(context, input, args.getInt("resolution"));
                } catch (Exception | OutOfMemoryError invalid) {
                    main.post(() -> job.finish("conversion_failed"));
                }
            }, "surface-media");
            job.worker.start();
        } catch (IOException | JSONException | SecurityException invalid) {
            if (active != null) { active.cancel("conversion_failed"); return; }
            done.accept(result(null, "invalid_input"));
        }
    }

    private final class Job {
        final File output;
        Consumer<JSONObject> done;
        Thread worker;
        Transformer transformer;
        final Runnable timeout = () -> cancel("timeout");

        Job(File output, Consumer<JSONObject> done) {
            this.output = output;
            this.done = done;
        }

        void finish(String error) {
            if (active != this) return;
            active = null;
            main.removeCallbacks(timeout);
            transformer = null;
            worker = null;
            if (error == null && output.length() == 0) error = "empty_output";
            if (error != null) output.delete();
            Consumer<JSONObject> callback = done;
            done = null;
            callback.accept(result(output, error));
        }

        void cancel(String reason) {
            if (active != this) return;
            Transformer pending = transformer;
            if (worker != null) worker.interrupt();
            // Invalidate the request before a synchronous cancellation callback.
            finish(reason);
            if (pending != null) {
                try { pending.cancel(); } catch (RuntimeException ignored) {}
                output.delete();
            }
        }

        void photo(File input, int edge, int quality) throws IOException {
            if (edge < 64 || edge > 4096 || quality < 1 || quality > 100) throw new IOException();
            Bitmap image = ImageDecoder.decodeBitmap(ImageDecoder.createSource(input), (decoder, info, source) -> {
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                int w = info.getSize().getWidth(), h = info.getSize().getHeight();
                if (w < 1 || h < 1 || w > 65536 || h > 65536 || (long)w * h > 100000000)
                    throw new IllegalArgumentException();
                double scale = Math.min(1d, edge / (double) Math.max(w, h));
                decoder.setTargetSize(Math.max(1, (int)(w * scale)), Math.max(1, (int)(h * scale)));
            });
            // No CREATE: a decode finishing after cancellation cannot recreate
            // a deleted cache file, even between the interrupt check and open.
            try (OutputStream stream = Files.newOutputStream(output.toPath(), StandardOpenOption.WRITE)) {
                if (Thread.currentThread().isInterrupted()) throw new IOException();
                if (!image.compress(Bitmap.CompressFormat.JPEG, quality, stream)) throw new IOException();
            } finally {
                image.recycle();
            }
            main.post(() -> {
                if (active == this) finish(null);
                else output.delete();
            });
        }

        void video(Context context, File input, int resolution) throws IOException {
            if (resolution != 720 && resolution != 1080) throw new IOException();
            int width, height;
            try (MediaMetadataRetriever metadata = new MediaMetadataRetriever()) {
                metadata.setDataSource(input.getPath());
                if (!"yes".equals(metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_VIDEO)))
                    throw new IOException();
                width = Integer.parseInt(metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH));
                height = Integer.parseInt(metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT));
            }
            if (width < 1 || height < 1 || Thread.currentThread().isInterrupted()) throw new IOException();
            int shortEdge = Math.min(resolution, Math.min(width, height));
            main.post(() -> {
                if (active != this) return;
                try {
                    EditedMediaItem item = new EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(input)))
                            .setEffects(new Effects(Collections.emptyList(), Collections.singletonList(
                                    Presentation.createForShortSide(shortEdge)))).build();
                    transformer = new Transformer.Builder(context)
                            .setVideoMimeType(MimeTypes.VIDEO_H264).setAudioMimeType(MimeTypes.AUDIO_AAC)
                            .addListener(new Transformer.Listener() {
                                @Override public void onCompleted(Composition composition, ExportResult result) {
                                    finish(null);
                                }
                                @Override public void onError(Composition composition, ExportResult result, ExportException error) {
                                    finish("conversion_failed");
                                }
                            }).build();
                    transformer.start(item, output.getPath());
                } catch (RuntimeException error) {
                    finish("conversion_failed");
                }
            });
        }
    }
}
