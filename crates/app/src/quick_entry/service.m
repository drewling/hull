#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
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
// any app. A press opens the composer with the frontmost app's selected text, remembering that app
// so closing the panel hands focus back to it.
static EventHotKeyRef hull_hot_key;
static EventHandlerRef hull_hot_key_handler;

// The text selected in `app`, read through Accessibility so the clipboard is untouched. Nil without
// Accessibility access, when nothing is selected, or when the app does not expose its selection.
static NSString *hull_selected_text(NSRunningApplication *app) {
    if (!app || !AXIsProcessTrusted()) return nil;
    AXUIElementRef element = AXUIElementCreateApplication(app.processIdentifier);
    AXUIElementSetMessagingTimeout(element, 0.2);
    // Chromium and Electron build their accessibility tree only when asked.
    AXUIElementSetAttributeValue(element, CFSTR("AXManualAccessibility"), kCFBooleanTrue);
    NSString *text = nil;
    CFTypeRef focused = NULL;
    if (AXUIElementCopyAttributeValue(element, kAXFocusedUIElementAttribute, &focused) == kAXErrorSuccess) {
        CFTypeRef selected = NULL;
        // Text fields answer AXSelectedText; web content (WebKit, Chromium) answers with a text marker range.
        if (AXUIElementCopyAttributeValue(focused, kAXSelectedTextAttribute, &selected) != kAXErrorSuccess || !selected) {
            CFTypeRef range = NULL;
            if (AXUIElementCopyAttributeValue(focused, CFSTR("AXSelectedTextMarkerRange"), &range) == kAXErrorSuccess) {
                AXUIElementCopyParameterizedAttributeValue(focused, CFSTR("AXStringForTextMarkerRange"), range, &selected);
                CFRelease(range);
            }
        }
        if (selected) {
            if (CFGetTypeID(selected) == CFStringGetTypeID()) text = [(__bridge NSString *)selected copy];
            CFRelease(selected);
        }
        CFRelease(focused);
    }
    CFRelease(element);
    return text.length > 0 ? text : nil;
}

static OSStatus hull_hot_key_pressed(EventHandlerCallRef __unused next, EventRef __unused event, void *__unused data) {
    HullQuickEntryService *service = hull_quick_entry_service;
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    BOOL elsewhere = ![front isEqual:NSRunningApplication.currentApplication];
    if (elsewhere) service.source = front;
    NSString *text = elsewhere ? hull_selected_text(front) : nil;
    service.callback(service.context, text ? front.localizedName.UTF8String : NULL, text.UTF8String, NULL, 0);
    return noErr;
}

void hull_quick_entry_hotkey_clear(void) {
    if (hull_hot_key) UnregisterEventHotKey(hull_hot_key);
    hull_hot_key = NULL;
}

// The virtual key code for a recorded key name, or -1 when macOS cannot hold it. Typed characters
// are found on the current keyboard layout, the way GPUI named them: through the Command layer when
// Command is held (some layouts, such as Dvorak-QWERTY, switch layout on Command) or when the layout
// has no Latin letters. Named keys are the same physical key on every layout.
static const struct {
    const char *name;
    int32_t code;
} hull_named_keys[] = {
    {"enter", kVK_Return}, {"tab", kVK_Tab},     {"space", kVK_Space}, {"left", kVK_LeftArrow},
    {"right", kVK_RightArrow}, {"down", kVK_DownArrow}, {"up", kVK_UpArrow}, {"f1", kVK_F1},
    {"f2", kVK_F2},       {"f3", kVK_F3},        {"f4", kVK_F4},       {"f5", kVK_F5},
    {"f6", kVK_F6},       {"f7", kVK_F7},        {"f8", kVK_F8},       {"f9", kVK_F9},
    {"f10", kVK_F10},     {"f11", kVK_F11},      {"f12", kVK_F12},
};

static UniChar hull_layout_char(const UCKeyboardLayout *layout, UInt16 code, UInt32 state) {
    UInt32 dead = 0;
    UniChar chars[4];
    UniCharCount length = 0;
    OSStatus status = UCKeyTranslate(layout, code, kUCKeyActionDown, state, LMGetKbdType(),
                                     kUCKeyTranslateNoDeadKeysMask, &dead, 4, &length, chars);
    return status == noErr && length == 1 ? chars[0] : 0;
}

int32_t hull_quick_entry_key_code(const char *key, bool command) {
    for (size_t index = 0; index < sizeof(hull_named_keys) / sizeof(hull_named_keys[0]); index++) {
        if (strcmp(key, hull_named_keys[index].name) == 0) return hull_named_keys[index].code;
    }
    NSString *name = [NSString stringWithUTF8String:key];
    if (name.length != 1) return -1;
    UniChar wanted = [name characterAtIndex:0];
    int32_t found = -1;
    TISInputSourceRef source = TISCopyCurrentKeyboardLayoutInputSource();
    CFDataRef data = source ? TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) : NULL;
    if (data) {
        const UCKeyboardLayout *layout = (const UCKeyboardLayout *)CFDataGetBytePtr(data);
        UniChar plain = hull_layout_char(layout, 0, 0);
        UInt32 state = command || (plain > 127 && hull_layout_char(layout, 0, cmdKey >> 8) <= 127) ? cmdKey >> 8 : 0;
        // The main keys come before the keypad, so "1" is the digit row.
        for (UInt16 code = 0; code < 128 && found < 0; code++) {
            if (hull_layout_char(layout, code, state) == wanted) found = code;
        }
    }
    if (source) CFRelease(source);
    return found;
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
