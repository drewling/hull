#import <AppKit/AppKit.h>

// The "Send to Hull" item in the Services menu (NSServices in Info.plist) calls this provider with
// the selected text or Finder files. It hands them to Rust on the main thread and returns at once.
typedef void (*HullQuickEntryCallback)(void *context, const char *source_app, const char *text,
                                       const char *const *paths, size_t path_count);

@interface HullQuickEntryService : NSObject
@property(nonatomic) void *context;
@property(nonatomic) HullQuickEntryCallback callback;
@end

@implementation HullQuickEntryService
- (void)sendToHull:(NSPasteboard *)pasteboard userData:(NSString *)userData error:(NSString **)error {
    NSArray<NSURL *> *urls = [pasteboard readObjectsForClasses:@[ NSURL.class ]
                                                       options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}];
    NSString *text = urls.count > 0 ? nil : [pasteboard stringForType:NSPasteboardTypeString];
    if (urls.count == 0 && text.length == 0) {
        if (error) *error = @"Select some text or a file to send to Hull.";
        return;
    }
    // A service runs while the app it was chosen in is still frontmost.
    NSString *source = NSWorkspace.sharedWorkspace.frontmostApplication.localizedName;
    NSMutableArray<NSString *> *paths = [NSMutableArray arrayWithCapacity:urls.count];
    for (NSURL *url in urls) {
        if (url.path) [paths addObject:url.path];
    }
    const char **cpaths = paths.count ? calloc(paths.count, sizeof(char *)) : NULL;
    for (NSUInteger index = 0; index < paths.count; index++) {
        cpaths[index] = paths[index].fileSystemRepresentation;
    }
    self.callback(self.context, source.UTF8String, text.UTF8String, cpaths, paths.count);
    free(cpaths);
}
@end

static HullQuickEntryService *hull_quick_entry_service;

void hull_quick_entry_register(void *context, HullQuickEntryCallback callback) {
    hull_quick_entry_service = [HullQuickEntryService new];
    hull_quick_entry_service.context = context;
    hull_quick_entry_service.callback = callback;
    NSApp.servicesProvider = hull_quick_entry_service;
    NSUpdateDynamicServices();
}
