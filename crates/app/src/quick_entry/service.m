#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>

// The "Send to Hull" item in the Services menu (NSServices in Info.plist) calls this provider with
// the selected text or Finder files. It hands them to Rust on the main thread and returns at once.
// macOS activates Hull to run the service, so the provider remembers the app the user was in to
// name it and to hand focus back when the panel closes.
typedef void (*HullQuickEntryCallback)(void *context, const char *source_app, const char *text,
                                       const char *const *paths, size_t path_count);

@interface HullQuickEntryService : NSObject
@property(nonatomic) void *context;
@property(nonatomic) HullQuickEntryCallback callback;
@property(nonatomic, strong) NSRunningApplication *previous;
@property(nonatomic, strong) NSRunningApplication *source;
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
    self.source = self.previous;
    NSString *source = self.source.localizedName;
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
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (![front isEqual:NSRunningApplication.currentApplication]) hull_quick_entry_service.previous = front;
    [NSWorkspace.sharedWorkspace.notificationCenter
        addObserverForName:NSWorkspaceDidActivateApplicationNotification
                    object:nil
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                  NSRunningApplication *app = note.userInfo[NSWorkspaceApplicationKey];
                  if (![app isEqual:NSRunningApplication.currentApplication]) {
                      hull_quick_entry_service.previous = app;
                  }
                }];
    NSApp.servicesProvider = hull_quick_entry_service;
    NSUpdateDynamicServices();
}

// Returns focus to the app the last request came from, if Hull still has it.
void hull_quick_entry_return(void) {
    NSRunningApplication *source = hull_quick_entry_service.source;
    hull_quick_entry_service.source = nil;
    if (source && !source.terminated && NSApp.active) [source activateWithOptions:0];
}

// The global shortcut. Carbon's hot key registration needs no Accessibility permission and fires in
// any app. A press opens the composer with nothing selected, remembering the frontmost app so
// closing the panel hands focus back to it.
static EventHotKeyRef hull_hot_key;
static EventHandlerRef hull_hot_key_handler;

static OSStatus hull_hot_key_pressed(EventHandlerCallRef __unused next, EventRef __unused event, void *__unused data) {
    HullQuickEntryService *service = hull_quick_entry_service;
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (![front isEqual:NSRunningApplication.currentApplication]) service.source = front;
    service.callback(service.context, NULL, NULL, NULL, 0);
    return noErr;
}

void hull_quick_entry_hotkey_clear(void) {
    if (hull_hot_key) UnregisterEventHotKey(hull_hot_key);
    hull_hot_key = NULL;
}

// Replaces the registered shortcut. `modifiers` are Carbon flags. Returns an OSStatus, 0 on success.
int32_t hull_quick_entry_hotkey(uint32_t key_code, uint32_t modifiers) {
    hull_quick_entry_hotkey_clear();
    if (!hull_quick_entry_service) return paramErr;
    if (!hull_hot_key_handler) {
        EventTypeSpec pressed = {kEventClassKeyboard, kEventHotKeyPressed};
        OSStatus status = InstallApplicationEventHandler(&hull_hot_key_pressed, 1, &pressed, NULL,
                                                         &hull_hot_key_handler);
        if (status != noErr) return status;
    }
    EventHotKeyID identifier = {'Hull', 1};
    return RegisterEventHotKey(key_code, modifiers, identifier, GetApplicationEventTarget(), kEventHotKeyExclusive,
                               &hull_hot_key);
}
