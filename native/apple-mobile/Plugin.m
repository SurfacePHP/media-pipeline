#import "SurfaceApplePlugin.h"
#if TARGET_OS_IOS
#include "Conversion.h"
#endif

SURFACE_APPLE_PLUGIN(media_pipeline, ^(NSString *op, NSDictionary *args, SurfaceCompletion done) {
#if TARGET_OS_IOS
    convertMedia(op, args, done);
#else
    done(nil, @"unsupported_platform");
#endif
})
