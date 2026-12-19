<?php

declare(strict_types=1);

namespace Surface\MediaPipeline;

use InvalidArgumentException;
use Surface\Native;
use Surface\NativeRequest;

final class MediaPipeline
{
    public static function photo(string $path, int $maxEdge = 1600, int $quality = 82): NativeRequest
    {
        self::validate($path);
        if ($maxEdge < 64 || $maxEdge > 4096 || $quality < 1 || $quality > 100) {
            throw new InvalidArgumentException('Use a 64–4096 pixel edge and JPEG quality 1–100.');
        }
        return Native::request('media_pipeline', 'photo', compact('path', 'maxEdge', 'quality'));
    }

    public static function video(string $path, int $resolution = 720): NativeRequest
    {
        self::validate($path);
        if (!in_array($resolution, [720, 1080], true)) {
            throw new InvalidArgumentException('Expected 720 or 1080.');
        }
        return Native::request('media_pipeline', 'video', compact('path', 'resolution'));
    }

    private static function validate(string $path): void
    {
        $absolute = PHP_OS_FAMILY === 'Windows'
            ? preg_match('~^[A-Za-z]:[\\\\/]~', $path)
            : str_starts_with($path, '/');
        if (!$absolute || str_contains($path, "\0")) {
            throw new InvalidArgumentException('Expected an absolute, app-private file path.');
        }
    }
}
