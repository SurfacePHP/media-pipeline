<p align="center">
  <a href="https://github.com/SurfacePHP/surface"><img src="docs/banner.svg" alt="SurfacePHP Media Pipeline" width="100%"></a>
</p>

<p align="center"><strong>Prepare app-private photos and videos for upload with SurfacePHP</strong></p>

<p align="center"><a href="LICENSE">MIT</a> · <a href="https://opencollective.com/surfacephp">Sponsor SurfacePHP</a></p>

Resize photos and prepare videos for upload in standalone and custom builds.
Surface Go does not include this plugin.

```sh
# In an application with the local catalog configured:
surface plugin add media-pipeline
```

Use an absolute path to an app-private file. Copy external picker content into
private storage first. Android accepts the files, cache and no-backup directories;
iOS accepts files in the app data container.

```php
use Surface\MediaPipeline\MediaPipeline;

MediaPipeline::photo($path, maxEdge: 1600, quality: 82)->then($upload, $failed);
// Alternatively, when no conversion is running:
MediaPipeline::video($videoPath, resolution: 720)->then($upload, $failed);
```

Provide closures. Successful conversion returns `path`, `bytes` and `mime`.
The source stays untouched. The app owns the temporary output: upload or move
it promptly, then delete it. Check the size before uploading. Re-encoding
does not guarantee a smaller file.

* Photos: JPEG, maximum edge 64–4096 pixels, quality 1–100. Alpha and animation
  are not preserved. Android uses ImageDecoder, iOS uses ImageIO.
* Video: MP4, 720 or 1080. Android uses Media3 with H.264/AAC and caps the
  short edge. iOS uses AVFoundation's corresponding export preset.
  Codec support depends on the device. Long exports are cancelled after
   roughly four minutes on mobile. Keep the app foregrounded. iOS checks the
   input is a nonempty regular file in the app container with a single link.
   Both platforms discard partial outputs when the host closes. On iOS an
   export that never replies now releases the single conversion slot after
   240 seconds (`timeout`); a late export cannot replace the next result. The Android
  decoder rejects images larger than 100 megapixels or 65,536 pixels per edge.

Run `php tests/contract.php /path/to/surface/autoload.php` for PHP boundary
tests. Verify real output on each target, including rotated images, portrait
video, silent clips, damaged files and storage exhaustion.


## Desktop support

Linux, macOS and Windows use a trusted FFmpeg executable on PATH with libx264
and AAC support. Use current FFmpeg with the scale filter. Supply an absolute
path under the app storage directory (`SURFACE_DATA_DIR`, or the user data
directory for `SURFACE_APP_ID`). Only use trusted local media. Linux requires
`/proc/self/fd`. The native library comes from the local catalog on supported
hosts; for source builds use the matching `native/<platform>` Cargo project.

### Errors and migration

The PHP signatures are unchanged in version 1. Desktop photo inputs use the
JPEG, PNG or WebP demuxers; videos use MP4/MOV, Matroska/WebM or AVI. Passing
a still image to `video()` or a video to `photo()` now fails. A portrait clip
keeps its orientation within 720×1280 or 1080×1920. Landscape limits are
1280×720 and 1920×1080 respectively. Smaller sources are not upscaled.
Desktop FFmpeg drops source metadata and has a 540-second conversion limit.

Catch `InvalidArgumentException` for invalid arguments. Handle a native error
for missing codecs, unavailable FFmpeg, a busy converter, timeouts, unsupported
input or write failures. Wait for completion before retrying. On desktop a
result stays temporary until collected. Always consume the request. The SDK
stops an active converter on normal shutdown. Linux also stops the child
process if its host is killed.
