#import "SurfaceApplePlugin.h"
#import <AVFoundation/AVFoundation.h>
#import <ImageIO/ImageIO.h>

static BOOL privateFile(NSString *path) {
    if (![path isKindOfClass:NSString.class] || !path.isAbsolutePath) return NO;
    NSString *resolved = path.stringByResolvingSymlinksInPath;
    NSString *root = [NSHomeDirectory().stringByResolvingSymlinksInPath stringByAppendingString:@"/"];
    BOOL directory = NO;
    return [resolved hasPrefix:root] &&
        [[NSFileManager defaultManager] fileExistsAtPath:resolved isDirectory:&directory] && !directory;
}

static BOOL writeJPEG(NSURL *source, NSURL *output, NSInteger edge, NSInteger quality) {
    if (edge < 64 || edge > 4096 || quality < 1 || quality > 100) return NO;
    CGImageSourceRef reader = CGImageSourceCreateWithURL((__bridge CFURLRef)source, NULL);
    if (!reader) return NO;
    NSDictionary *options = @{
        (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
        (__bridge id)kCGImageSourceCreateThumbnailWithTransform: @YES,
        (__bridge id)kCGImageSourceThumbnailMaxPixelSize: @(edge)
    };
    CGImageRef image = CGImageSourceCreateThumbnailAtIndex(reader, 0, (__bridge CFDictionaryRef)options);
    CFRelease(reader);
    if (!image) return NO;
    CGImageDestinationRef writer = CGImageDestinationCreateWithURL((__bridge CFURLRef)output,
                                                                    CFSTR("public.jpeg"), 1, NULL);
    BOOL success = NO;
    if (writer) {
        NSDictionary *settings = @{(__bridge id)kCGImageDestinationLossyCompressionQuality: @(quality / 100.0)};
        CGImageDestinationAddImage(writer, image, (__bridge CFDictionaryRef)settings);
        success = CGImageDestinationFinalize(writer);
        CFRelease(writer);
    }
    CGImageRelease(image);
    return success;
}

SURFACE_APPLE_PLUGIN(media_pipeline, ^(NSString *op, NSDictionary *args, SurfaceCompletion done) {
    static BOOL active = NO;
    if (active) { done(nil, @"busy"); return; }
    BOOL photo = [op isEqualToString:@"photo"];
    if ((!photo && ![op isEqualToString:@"video"]) || !privateFile(args[@"path"])) {
        done(nil, @"invalid_input"); return;
    }
    active = YES;
    NSURL *input = [NSURL fileURLWithPath:[args[@"path"] stringByResolvingSymlinksInPath]];
    NSString *name = [NSUUID.UUID.UUIDString stringByAppendingPathExtension:(photo ? @"jpg" : @"mp4")];
    NSURL *output = [NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:name]];
    void (^finish)(BOOL) = ^(BOOL success) {
        dispatch_async(dispatch_get_main_queue(), ^{
            active = NO;
            NSNumber *size = nil;
            [output getResourceValue:&size forKey:NSURLFileSizeKey error:nil];
            if (!success || !size.unsignedLongLongValue) {
                [[NSFileManager defaultManager] removeItemAtURL:output error:nil];
                done(nil, @"conversion_failed"); return;
            }
            done(@{@"path": output.path, @"bytes": size, @"mime": (photo ? @"image/jpeg" : @"video/mp4")}, nil);
        });
    };
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (photo) {
            finish(writeJPEG(input, output, [args[@"maxEdge"] integerValue], [args[@"quality"] integerValue]));
            return;
        }
        NSInteger resolution = [args[@"resolution"] integerValue];
        if (resolution != 720 && resolution != 1080) { finish(NO); return; }
        NSString *preset = resolution == 720 ? AVAssetExportPreset1280x720 : AVAssetExportPreset1920x1080;
        AVURLAsset *asset = [AVURLAsset URLAssetWithURL:input options:nil];
        AVAssetExportSession *exporter = [[AVAssetExportSession alloc] initWithAsset:asset presetName:preset];
        if (![exporter.supportedFileTypes containsObject:AVFileTypeMPEG4]) { finish(NO); return; }
        exporter.outputURL = output;
        exporter.outputFileType = AVFileTypeMPEG4;
        exporter.shouldOptimizeForNetworkUse = YES;
        [exporter exportAsynchronouslyWithCompletionHandler:^{
            finish(exporter.status == AVAssetExportSessionStatusCompleted);
        }];
        __weak AVAssetExportSession *pending = exporter;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 240 * NSEC_PER_SEC),
                       dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            if (pending.status == AVAssetExportSessionStatusExporting ||
                pending.status == AVAssetExportSessionStatusWaiting) [pending cancelExport];
        });
    });
})
