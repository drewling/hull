#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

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

void *hull_control_glass_backdrop_create(void *native_view) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        HullControlGlass *backdrop = [[HullControlGlass alloc] initWithFrame:NSZeroRect];
        backdrop.wantsLayer = YES;
        [backdrop setAccessibilityElement:NO];
        [view.superview addSubview:backdrop positioned:NSWindowBelow relativeTo:nil];
        return (__bridge_retained void *)backdrop;
    }
#endif
    return NULL;
}

void hull_control_glass_backdrop_frame(void *handle, void *native_view, float x, float width,
                                       float red, float green, float blue) {
    NSView *backdrop = (__bridge NSView *)handle;
    NSView *view = (__bridge NSView *)native_view;
    if (backdrop.superview == nil || backdrop.superview != view.superview) return;
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x, NSMinY(bounds), width, NSHeight(bounds));
    NSRect frame = [view convertRect:rect toView:backdrop.superview];
    if (!NSEqualRects(backdrop.frame, frame)) backdrop.frame = frame;
    backdrop.layer.backgroundColor = [NSColor colorWithSRGBRed:red green:green blue:blue alpha:1].CGColor;
}

void *hull_control_glass_create(void *native_view, float radius, bool below) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        HullControlGlass *overlay = [[HullControlGlass alloc] initWithFrame:NSZeroRect];
        overlay.wantsLayer = YES;
        overlay.layer.masksToBounds = YES;
        NSGlassEffectView *glass = [[NSGlassEffectView alloc] initWithFrame:NSZeroRect];
        glass.style = NSGlassEffectViewStyleRegular;
        glass.cornerRadius = radius;
        [glass setAccessibilityElement:NO];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
        if (@available(macOS 27.0, *)) glass.effectIsInteractive = NO;
#endif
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

void hull_control_glass_frame(void *handle, void *native_view, float x, float y, float width, float height, float clipX, float clipY, float clipWidth, float clipHeight, bool visible, float opacity, float radius) {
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
    NSRect clip = NSMakeRect(NSMinX(bounds) + clipX,
        view.isFlipped ? NSMinY(bounds) + clipY : NSMaxY(bounds) - clipY - clipHeight,
        clipWidth, clipHeight);
    NSRect frame = [view convertRect:rect toView:glass.superview];
    NSRect clipFrame = [view convertRect:clip toView:glass.superview];
    if (!NSEqualRects(glass.frame, clipFrame)) glass.frame = clipFrame;
    NSView *material = glass.subviews.firstObject;
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) ((NSGlassEffectView *)material).cornerRadius = radius;
#endif
    NSRect materialFrame = [glass convertRect:frame fromView:glass.superview];
    if (!NSEqualRects(material.frame, materialFrame)) material.frame = materialFrame;
}

void hull_control_glass_destroy(void *handle) {
    NSView *glass = (__bridge_transfer NSView *)handle;
    [glass removeFromSuperview];
}
