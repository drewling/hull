#import <AppKit/AppKit.h>

#if __has_include(<AppKit/NSGlassEffectView.h>)
@interface HullControlGlass : NSView
@end

@implementation HullControlGlass
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end
#endif

bool hull_control_glass_available(void *native_view) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        return view.superview != nil &&
            !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    }
#endif
    return false;
}

void *hull_control_glass_create(void *native_view, float radius, bool below) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        HullControlGlass *overlay = [[HullControlGlass alloc] initWithFrame:NSZeroRect];
        NSGlassEffectView *glass = [[NSGlassEffectView alloc] initWithFrame:NSZeroRect];
        glass.style = NSGlassEffectViewStyleRegular;
        glass.cornerRadius = radius;
        [glass setAccessibilityElement:NO];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
        if (@available(macOS 27.0, *)) glass.effectIsInteractive = NO;
#endif
        glass.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        [overlay addSubview:glass];
        [overlay setAccessibilityElement:NO];
        [view.superview addSubview:overlay positioned:below ? NSWindowBelow : NSWindowAbove relativeTo:view];
        return (__bridge_retained void *)overlay;
    }
#endif
    return NULL;
}

void hull_control_glass_tint(void *handle, float red, float green, float blue, float alpha) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *overlay = (__bridge NSView *)handle;
        NSGlassEffectView *glass = (NSGlassEffectView *)overlay.subviews.firstObject;
        glass.tintColor = [NSColor colorWithSRGBRed:red green:green blue:blue alpha:alpha];
    }
#endif
}

void hull_control_glass_frame(void *handle, void *native_view, float x, float y, float width, float height, bool visible, float opacity) {
    NSView *glass = (__bridge NSView *)handle;
    NSView *view = (__bridge NSView *)native_view;
    if (glass.superview == nil || glass.superview != view.superview) return;
    glass.hidden = !visible || opacity <= 0;
    if (glass.hidden) return;
    glass.alphaValue = opacity;
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x,
        view.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height,
        width, height);
    NSRect frame = [view convertRect:rect toView:glass.superview];
    if (!NSEqualRects(glass.frame, frame)) glass.frame = frame;
}

void hull_control_glass_destroy(void *handle) {
    NSView *glass = (__bridge_transfer NSView *)handle;
    [glass removeFromSuperview];
}
