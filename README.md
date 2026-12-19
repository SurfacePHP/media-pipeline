# SurfacePHP Media Pipeline

Resize photos and prepare videos for upload in custom Android and iOS builds.
Surface Go does not include this plugin.

```sh
composer config repositories.media-pipeline vcs https://github.com/SurfacePHP/media-pipeline.git
composer require surfacephp/media-pipeline:dev-main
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
  roughly four minutes. Keep the app foregrounded.

Run `php tests/contract.php /path/to/surface/autoload.php` for PHP boundary
tests. Verify real output on each target, including rotated images, portrait
video, silent clips, damaged files and storage exhaustion.


## Desktop support

Linux, macOS and Windows use a trusted FFmpeg executable on PATH with libx264 and AAC support. Supply an absolute path under the app storage directory. Only use trusted local media. Delete returned files after upload. Build the matching native/<platform> Cargo project and put the library into the project plugin cache.
