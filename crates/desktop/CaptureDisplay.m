#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>

// CGVirtualDisplay is an undocumented macOS interface and may change between releases.
@interface HullVirtualDescriptor : NSObject
@property(nonatomic, copy) NSString *name;
@property(nonatomic) unsigned int maxPixelsWide, maxPixelsHigh, vendorID, productID, serialNum;
@property(nonatomic) CGSize sizeInMillimeters;
- (void)setDispatchQueue:(dispatch_queue_t)queue;
@end
@interface HullVirtualMode : NSObject
- (instancetype)initWithWidth:(NSUInteger)width height:(NSUInteger)height refreshRate:(CGFloat)rate;
@end
@interface HullVirtualSettings : NSObject
@property(nonatomic, strong) NSArray *modes;
@property(nonatomic) unsigned int hiDPI;
@end
@interface HullVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(id)descriptor;
- (BOOL)applySettings:(id)settings;
@property(nonatomic, readonly) CGDirectDisplayID displayID;
@end

void *hull_display_create(const char *name, unsigned int width, unsigned int height, unsigned int serial, unsigned int *displayID) {
    Class descriptorClass = NSClassFromString(@"CGVirtualDisplayDescriptor");
    Class displayClass = NSClassFromString(@"CGVirtualDisplay");
    Class modeClass = NSClassFromString(@"CGVirtualDisplayMode");
    Class settingsClass = NSClassFromString(@"CGVirtualDisplaySettings");
    if (!descriptorClass || !displayClass || !modeClass || !settingsClass) return NULL;
    HullVirtualDescriptor *descriptor = [[descriptorClass alloc] init];
    descriptor.name = [NSString stringWithUTF8String:name];
    descriptor.maxPixelsWide = width; descriptor.maxPixelsHigh = height;
    descriptor.sizeInMillimeters = CGSizeMake(width * 25.4 / 96.0, height * 25.4 / 96.0);
    descriptor.vendorID = 0x4855; descriptor.productID = 0x4c4c; descriptor.serialNum = serial;
    [descriptor setDispatchQueue:dispatch_get_main_queue()];
    HullVirtualDisplay *display = [[displayClass alloc] initWithDescriptor:descriptor];
    if (!display) return NULL;
    HullVirtualMode *mode = [[modeClass alloc] initWithWidth:width height:height refreshRate:60];
    HullVirtualSettings *settings = [[settingsClass alloc] init];
    settings.hiDPI = 0; settings.modes = @[mode];
    if (![display applySettings:settings]) return NULL;
    *displayID = display.displayID;
    return (__bridge_retained void *)display;
}
void hull_display_release(void *display) { if (display) CFRelease(display); }
