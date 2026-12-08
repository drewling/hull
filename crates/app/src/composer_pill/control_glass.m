#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

#if __has_include(<AppKit/NSGlassEffectView.h>)
@interface HullControlGlass : NSView
@end

@implementation HullControlGlass
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end
#endif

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

void *hull_control_glass_create(void *native_view, float radius) {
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
        [view.superview addSubview:overlay positioned:NSWindowBelow relativeTo:view];
        return (__bridge_retained void *)overlay;
    }
#endif
    return NULL;
}

void hull_control_glass_tint(void *handle, float red, float green, float blue, float alpha, bool dark) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *overlay = (__bridge NSView *)handle;
        NSGlassEffectView *glass = (NSGlassEffectView *)overlay.subviews.firstObject;
        // Glass follows the system appearance unless told otherwise; Hull's override wins.
        overlay.appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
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

// A gradient drawn natively under the controls' glass, so the glass frosts and refracts it.
void *hull_control_glass_glow_create(void *native_view) {
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSView *view = (__bridge NSView *)native_view;
        HullControlGlass *glow = [[HullControlGlass alloc] initWithFrame:NSZeroRect];
        glow.layer = [CAGradientLayer layer];
        glow.wantsLayer = YES;
        [glow setAccessibilityElement:NO];
        [view.superview addSubview:glow positioned:NSWindowBelow relativeTo:view];
        return (__bridge_retained void *)glow;
    }
#endif
    return NULL;
}

void hull_control_glass_glow_frame(void *handle, void *native_view, float x, float y, float width,
                                   float height, float radius, float opacity, const float *rgb,
                                   float middle) {
    NSView *glow = (__bridge NSView *)handle;
    NSView *view = (__bridge NSView *)native_view;
    if (glow.superview == nil || glow.superview != view.superview) return;
    glow.hidden = opacity <= 0;
    if (glow.hidden) return;
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x,
        view.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height, width, height);
    NSRect frame = [view convertRect:rect toView:glow.superview];
    if (!NSEqualRects(glow.frame, frame)) glow.frame = frame;
    CAGradientLayer *layer = (CAGradientLayer *)glow.layer;
    NSMutableArray *colors = [NSMutableArray arrayWithCapacity:3];
    for (int i = 0; i < 3; i++) {
        [colors addObject:(__bridge id)[NSColor colorWithSRGBRed:rgb[3 * i] green:rgb[3 * i + 1]
                                                            blue:rgb[3 * i + 2] alpha:1].CGColor];
    }
    layer.colors = colors;
    layer.locations = @[@0, @(middle), @1];
    // The first colour sits at the top right and the last at the bottom left.
    layer.startPoint = CGPointMake(1, 1);
    layer.endPoint = CGPointMake(0, 0);
    layer.cornerRadius = radius;
    layer.opacity = opacity;
}

void hull_control_glass_destroy(void *handle) {
    NSView *glass = (__bridge_transfer NSView *)handle;
    [glass removeFromSuperview];
}

// A backdrop blur laid over the app's Metal view. It blurs whatever the window shows beneath it,
// so a dialog drawn by GPUI can enter out of focus. The blur filter is private Core Animation
// API; if it is missing the view stays hidden and the dialog simply enters sharp.
@interface HullBlurView : NSView
@end

@implementation HullBlurView
- (NSView *)hitTest:(NSPoint)point { return nil; }
- (CALayer *)makeBackingLayer {
    Class backdrop = NSClassFromString(@"CABackdropLayer");
    return backdrop ? [backdrop layer] : [CALayer layer];
}
@end

void *hull_blur_create(void *native_view) {
    NSView *view = (__bridge NSView *)native_view;
    if (view.superview == nil || NSClassFromString(@"CABackdropLayer") == nil
        || NSClassFromString(@"CAFilter") == nil) return NULL;
    HullBlurView *blur = [[HullBlurView alloc] initWithFrame:NSZeroRect];
    blur.wantsLayer = YES;
    blur.layer.masksToBounds = YES;
    blur.hidden = YES;
    [blur setAccessibilityElement:NO];
    [view.superview addSubview:blur positioned:NSWindowAbove relativeTo:view];
    return (__bridge_retained void *)blur;
}

void hull_blur_frame(void *handle, void *native_view, float x, float y, float width, float height,
                     float radius, float corner) {
    NSView *blur = (__bridge NSView *)handle;
    NSView *view = (__bridge NSView *)native_view;
    if (blur.superview == nil || blur.superview != view.superview) return;
    blur.hidden = radius < 0.25;
    if (blur.hidden) return;
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x,
        view.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height, width, height);
    NSRect frame = [view convertRect:rect toView:blur.superview];
    if (!NSEqualRects(blur.frame, frame)) blur.frame = frame;
    blur.layer.cornerRadius = corner;
    Class filter_class = NSClassFromString(@"CAFilter");
    SEL make = NSSelectorFromString(@"filterWithType:");
    if (![filter_class respondsToSelector:make]) return;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Warc-performSelector-leaks"
    id filter = [filter_class performSelector:make withObject:@"gaussianBlur"];
#pragma clang diagnostic pop
    @try {
        [filter setValue:@(radius) forKey:@"inputRadius"];
        [filter setValue:@YES forKey:@"inputNormalizeEdges"];
        blur.layer.filters = @[filter];
    } @catch (NSException *exception) {
        blur.hidden = YES;
    }
}

void hull_blur_destroy(void *handle) {
    NSView *blur = (__bridge_transfer NSView *)handle;
    [blur removeFromSuperview];
}
