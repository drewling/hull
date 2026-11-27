#import <AppKit/AppKit.h>

#if __has_include(<AppKit/NSGlassEffectView.h>)
@interface HullSendGlass : NSView
@end

@implementation HullSendGlass
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end
#endif

bool hull_send_glass_available(void *native_view) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        return view.superview != nil &&
            !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    }
#endif
    return false;
}

void *hull_send_glass_create(void *native_view) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        HullSendGlass *overlay = [[HullSendGlass alloc] initWithFrame:NSZeroRect];
        NSGlassEffectView *glass = [[NSGlassEffectView alloc] initWithFrame:NSZeroRect];
        glass.style = NSGlassEffectViewStyleRegular;
        glass.cornerRadius = 14;
        [glass setAccessibilityElement:NO];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
        if (@available(macOS 27.0, *)) glass.effectIsInteractive = NO;
#endif
        glass.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        [overlay addSubview:glass];
        [overlay setAccessibilityElement:NO];
        [view.superview addSubview:overlay positioned:NSWindowAbove relativeTo:view];
        return (__bridge_retained void *)overlay;
    }
#endif
    return NULL;
}

void hull_send_glass_frame(void *handle, void *native_view, float x, float y, float width, float height, bool visible) {
    NSView *glass = (__bridge NSView *)handle;
    NSView *view = (__bridge NSView *)native_view;
    if (glass.superview == nil || glass.superview != view.superview) return;
    glass.hidden = !visible;
    if (!visible) return;
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x,
        view.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height,
        width, height);
    NSRect frame = [view convertRect:rect toView:glass.superview];
    if (!NSEqualRects(glass.frame, frame)) glass.frame = frame;
}

void hull_send_glass_destroy(void *handle) {
    NSView *glass = (__bridge_transfer NSView *)handle;
    [glass removeFromSuperview];
}
