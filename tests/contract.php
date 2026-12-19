<?php
declare(strict_types=1);

use Surface\MediaPipeline\MediaPipeline;
require ($argv[1] ?? dirname(__DIR__) . '/vendor/autoload.php');
require_once dirname(__DIR__) . '/src/MediaPipeline.php';

function surface_native_call(string $plugin, string $op, string $payload): string
{
    global $calls;
    $calls[] = [$plugin, $op, json_decode($payload, true)];
    return '{"ok":true,"value":{"path":"/cache/output","bytes":1024}}';
}

$calls = [];
foreach ([
    fn() => MediaPipeline::photo('relative.jpg'),
    fn() => MediaPipeline::photo('/file', 4097),
    fn() => MediaPipeline::photo('/file', quality: 0),
    fn() => MediaPipeline::video('/file', 360),
    fn() => MediaPipeline::video("file:///movie.mp4"),
] as $attempt) {
    try {
        $attempt();
        throw new LogicException('Invalid input accepted');
    } catch (InvalidArgumentException) {
    }
}
MediaPipeline::photo('/photo');
MediaPipeline::video('/video', 1080);
if ($calls !== [
    ['media_pipeline', 'photo', ['path' => '/photo', 'maxEdge' => 1600, 'quality' => 82]],
    ['media_pipeline', 'video', ['path' => '/video', 'resolution' => 1080]],
]) {
    throw new LogicException('Unexpected media calls');
}
echo "Media Pipeline PHP contract passed\n";
