package dev.surfacephp.plugins.media;

import android.app.Activity;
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
import java.util.Collections;
import java.util.function.Consumer;
import org.json.JSONException;
import org.json.JSONObject;

public final class MediaPipeline implements SurfacePlugin {
    private final Handler main = new Handler(Looper.getMainLooper());
    private Job active;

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
        if (active != null) { done.accept(result(null, "busy")); return; }
        boolean photo = "photo".equals(op);
        try {
            File input = new File(args.getString("path")).getCanonicalFile();
            boolean allowed = false;
            for (File root : new File[]{host.getFilesDir(), host.getCacheDir(), host.getNoBackupFilesDir()}) {
                if (input.getPath().startsWith(root.getCanonicalPath() + "/")) allowed = true;
            }
            if (!allowed || !input.isFile() || (!photo && !"video".equals(op))) throw new IOException();
            File output = File.createTempFile("surface-media-", photo ? ".jpg" : ".mp4", host.getCacheDir());
            Job job = new Job(output, done);
            active = job;
            main.postDelayed(job.timeout, 240000);
            new Thread(() -> {
                try {
                    if (photo) job.photo(input, args.getInt("maxEdge"), args.getInt("quality"));
                    else job.video(host, input, args.getInt("resolution"));
                } catch (Exception invalid) {
                    main.post(() -> job.finish("conversion_failed"));
                }
            }, "surface-media").start();
        } catch (IOException | JSONException invalid) {
            done.accept(result(null, "invalid_input"));
        }
    }

    private final class Job {
        final File output;
        final Consumer<JSONObject> done;
        Transformer transformer;
        final Runnable timeout = () -> {
            if (transformer != null) transformer.cancel();
            finish("timeout");
        };

        Job(File output, Consumer<JSONObject> done) {
            this.output = output;
            this.done = done;
        }

        void finish(String error) {
            if (active != this) return;
            active = null;
            main.removeCallbacks(timeout);
            if (error == null && output.length() == 0) error = "empty_output";
            if (error != null) output.delete();
            done.accept(result(output, error));
        }

        void photo(File input, int edge, int quality) throws IOException {
            if (edge < 64 || edge > 4096 || quality < 1 || quality > 100) throw new IOException();
            Bitmap image = ImageDecoder.decodeBitmap(ImageDecoder.createSource(input), (decoder, info, source) -> {
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                int w = info.getSize().getWidth(), h = info.getSize().getHeight();
                double scale = Math.min(1d, edge / (double) Math.max(w, h));
                decoder.setTargetSize(Math.max(1, (int)(w * scale)), Math.max(1, (int)(h * scale)));
            });
            try (FileOutputStream stream = new FileOutputStream(output)) {
                if (!image.compress(Bitmap.CompressFormat.JPEG, quality, stream)) throw new IOException();
            } finally {
                image.recycle();
            }
            main.post(() -> {
                if (active == this) finish(null);
                else output.delete();
            });
        }

        void video(Activity host, File input, int resolution) throws IOException {
            if (resolution != 720 && resolution != 1080) throw new IOException();
            int width, height;
            try (MediaMetadataRetriever metadata = new MediaMetadataRetriever()) {
                metadata.setDataSource(input.getPath());
                width = Integer.parseInt(metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH));
                height = Integer.parseInt(metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT));
            }
            int shortEdge = Math.min(resolution, Math.min(width, height));
            main.post(() -> {
                if (active != this) return;
                try {
                    EditedMediaItem item = new EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(input)))
                            .setEffects(new Effects(Collections.emptyList(), Collections.singletonList(
                                    Presentation.createForShortSide(shortEdge)))).build();
                    transformer = new Transformer.Builder(host.getApplicationContext())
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
