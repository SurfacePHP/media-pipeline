#import <AVFoundation/AVFoundation.h>
#import <ImageIO/ImageIO.h>
#include <sys/stat.h>

static BOOL mediaInteger(id value, NSInteger min, NSInteger max) {
    if (![value isKindOfClass:NSNumber.class] ||
        CFGetTypeID((__bridge CFTypeRef)value) == CFBooleanGetTypeID()) return NO;
    NSInteger number = [value integerValue];
    return number >= min && number <= max && [value isEqualToNumber:@(number)];
}

static NSURL *privateMediaFile(NSString *path) {
    if (![path isKindOfClass:NSString.class] || !path.isAbsolutePath ||
        [path rangeOfString:@"\0"].location != NSNotFound) return nil;
    NSString *resolved = path.stringByResolvingSymlinksInPath;
    NSString *root = [NSHomeDirectory().stringByResolvingSymlinksInPath stringByAppendingString:@"/"];
    struct stat info;
    if (![resolved hasPrefix:root] || lstat(resolved.fileSystemRepresentation, &info) ||
        !S_ISREG(info.st_mode) || info.st_nlink != 1 || info.st_size <= 0) return nil;
    return [NSURL fileURLWithPath:resolved];
}

static BOOL writeJPEG(NSURL *source, NSURL *output, NSInteger edge, NSInteger quality) {
    CGImageSourceRef reader = NULL;
    CGImageRef image = NULL;
    CGImageDestinationRef writer = NULL;
    @try {
        reader = CGImageSourceCreateWithURL((__bridge CFURLRef)source, NULL);
        if (!reader) return NO;
        NSDictionary *options = @{
            (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
            (__bridge id)kCGImageSourceCreateThumbnailWithTransform: @YES,
            (__bridge id)kCGImageSourceThumbnailMaxPixelSize: @(edge)
        };
        image = CGImageSourceCreateThumbnailAtIndex(reader, 0, (__bridge CFDictionaryRef)options);
        if (!image) return NO;
        writer = CGImageDestinationCreateWithURL((__bridge CFURLRef)output, CFSTR("public.jpeg"), 1, NULL);
        if (!writer) return NO;
        NSDictionary *settings = @{(__bridge id)kCGImageDestinationLossyCompressionQuality: @(quality / 100.0)};
        CGImageDestinationAddImage(writer, image, (__bridge CFDictionaryRef)settings);
        return CGImageDestinationFinalize(writer);
    } @finally {
        if (writer) CFRelease(writer);
        if (image) CGImageRelease(image);
        if (reader) CFRelease(reader);
    }
}

// The provider can complete after cancellation or never call its completion.
// Keep ownership of each output URL separate from the current conversion.
@interface SurfaceMediaConversion : NSObject
@property(nonatomic, copy) SurfaceCompletion reply;
@property(nonatomic, strong) NSURL *output;
@property(nonatomic, strong) AVAssetExportSession *session;
@property(nonatomic) BOOL photo, delivered;
- (void)finish:(NSString *)error;
- (void)convert:(NSURL *)input options:(NSDictionary *)args;
@end
static SurfaceMediaConversion *activeConversion;

@implementation SurfaceMediaConversion
- (void)finish:(NSString *)error {
    SurfaceCompletion done = self.reply;
    if (done && activeConversion == self) {
        self.reply = nil;
        activeConversion = nil;
        [NSNotificationCenter.defaultCenter removeObserver:self];
        AVAssetExportSession *session = self.session;
        self.session = nil;
        if (error) {
            @try { [session cancelExport]; }
            @catch (NSException *exception) {}
        } else {
            struct stat info;
            if (!lstat(self.output.path.fileSystemRepresentation, &info) &&
                S_ISREG(info.st_mode) && info.st_nlink == 1 && info.st_size > 0) {
                self.delivered = YES;
                done(@{@"path":self.output.path, @"bytes":@(info.st_size),
                       @"mime":self.photo ? @"image/jpeg" : @"video/mp4"}, nil);
                return;
            }
            error = @"conversion_failed";
        }
    }
    // A late encoder may recreate a file after the timeout removed it.
    // An already delivered file belongs to the application.
    if (!self.delivered) [NSFileManager.defaultManager removeItemAtURL:self.output error:NULL];
    if (done) done(nil, error);
}

- (void)close:(NSNotification *)note { [self finish:@"host_closed"]; }

- (void)exportVideo:(AVAssetExportSession *)session {
    if (activeConversion != self) return;
    @try {
        if (![session.supportedFileTypes containsObject:AVFileTypeMPEG4]) {
            [self finish:@"conversion_failed"]; return;
        }
        self.session = session;
        session.outputURL = self.output;
        session.outputFileType = AVFileTypeMPEG4;
        session.shouldOptimizeForNetworkUse = YES;
        __weak AVAssetExportSession *owner = session;
        [session exportAsynchronouslyWithCompletionHandler:^{
            dispatch_async(dispatch_get_main_queue(), ^{
                BOOL ok = owner.status == AVAssetExportSessionStatusCompleted;
                [self finish:ok ? nil : @"conversion_failed"];
            });
        }];
    } @catch (NSException *exception) { [self finish:@"conversion_failed"]; }
}

- (void)convert:(NSURL *)input options:(NSDictionary *)args {
    NSString *name = [NSUUID.UUID.UUIDString stringByAppendingPathExtension:self.photo ? @"jpg" : @"mp4"];
    self.output = [NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:name]];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(close:)
        name:UIApplicationWillTerminateNotification object:nil];
    __weak SurfaceMediaConversion *owner = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 240 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        [owner finish:@"timeout"];
    });
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool {
            @try {
                if (self.photo) {
                    BOOL ok = writeJPEG(input, self.output, [args[@"maxEdge"] integerValue], [args[@"quality"] integerValue]);
                    dispatch_async(dispatch_get_main_queue(), ^{ [self finish:ok ? nil : @"conversion_failed"]; });
                } else {
                    NSString *preset = [args[@"resolution"] integerValue] == 720
                        ? AVAssetExportPreset1280x720 : AVAssetExportPreset1920x1080;
                    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:input options:nil];
                    AVAssetExportSession *session = [[AVAssetExportSession alloc] initWithAsset:asset presetName:preset];
                    dispatch_async(dispatch_get_main_queue(), ^{ [self exportVideo:session]; });
                }
            } @catch (NSException *exception) {
                dispatch_async(dispatch_get_main_queue(), ^{ [self finish:@"conversion_failed"]; });
            }
        }
    });
}
@end

static void convertMedia(NSString *op, NSDictionary *args, SurfaceCompletion done) {
    if (activeConversion) { done(nil, @"busy"); return; }
    BOOL photo = [op isEqual:@"photo"];
    BOOL valid = photo
        ? mediaInteger(args[@"maxEdge"], 64, 4096) && mediaInteger(args[@"quality"], 1, 100)
        : [op isEqual:@"video"] && (mediaInteger(args[@"resolution"], 720, 720) ||
                                    mediaInteger(args[@"resolution"], 1080, 1080));
    NSURL *input = valid ? privateMediaFile(args[@"path"]) : nil;
    if (!input) { done(nil, @"invalid_input"); return; }
    SurfaceMediaConversion *job = activeConversion = [SurfaceMediaConversion new];
    job.photo = photo;
    job.reply = done;
    @try { [job convert:input options:args]; }
    @catch (NSException *exception) { [job finish:@"conversion_failed"]; }
}
