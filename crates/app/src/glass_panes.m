#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

@interface HullGlassPaneHost : NSView
@property(nonatomic, strong) CAShapeLayer *backdrop;
@property(nonatomic, strong) NSView *pane;
@end

@implementation HullGlassPaneHost
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end

void *hull_glass_panes_create(void *native_view) {
    NSView *view = (__bridge NSView *)native_view;
    NSView *parent = view.superview;
    if (parent == nil) return NULL;
    HullGlassPaneHost *host = [[HullGlassPaneHost alloc] initWithFrame:parent.bounds];
    host.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    host.wantsLayer = YES;
    CAShapeLayer *backdrop = [CAShapeLayer layer];
    backdrop.fillRule = kCAFillRuleEvenOdd;
    [host.layer addSublayer:backdrop];
    host.backdrop = backdrop;
    NSView *pane;
#if __has_include(<AppKit/NSGlassEffectView.h>)
    if (@available(macOS 26.0, *)) {
        NSGlassEffectView *glass = [[NSGlassEffectView alloc] initWithFrame:NSZeroRect];
        glass.style = NSGlassEffectViewStyleRegular;
        [glass setAccessibilityElement:NO];
        pane = glass;
    } else
#endif
    {
        NSVisualEffectView *glass = [[NSVisualEffectView alloc] initWithFrame:NSZeroRect];
        glass.material = NSVisualEffectMaterialSidebar;
        glass.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        glass.state = NSVisualEffectStateActive;
        [glass setAccessibilityElement:NO];
        pane = glass;
    }
    pane.hidden = YES;
    [host addSubview:pane];
    host.pane = pane;
    [host setAccessibilityElement:NO];
    [parent addSubview:host positioned:NSWindowBelow relativeTo:view];
    return (__bridge_retained void *)host;
}

void hull_glass_panes_update(void *handle, void *native_view, float x, float y, float width, float height, bool visible, float red, float green, float blue) {
    HullGlassPaneHost *host = (__bridge HullGlassPaneHost *)handle;
    NSView *view = (__bridge NSView *)native_view;
    NSView *parent = view.superview;
    if (parent == nil) return;
    if (host.superview != parent) {
        [host removeFromSuperview];
        host.frame = parent.bounds;
        [parent addSubview:host positioned:NSWindowBelow relativeTo:view];
    }
    NSRect bounds = view.bounds;
    NSRect rect = NSMakeRect(NSMinX(bounds) + x,
        view.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height,
        width, height);
    rect = [view convertRect:rect toView:host];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    host.backdrop.frame = host.bounds;
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathAddRect(path, NULL, NSRectToCGRect(host.bounds));
    if (visible) CGPathAddRect(path, NULL, NSRectToCGRect(rect));
    host.backdrop.path = path;
    CGPathRelease(path);
    host.backdrop.fillColor = [NSColor colorWithSRGBRed:red green:green blue:blue alpha:1].CGColor;
    host.pane.hidden = !visible;
    if (visible) host.pane.frame = rect;
    [CATransaction commit];
}

void hull_glass_panes_destroy(void *handle) {
    NSView *host = (__bridge_transfer NSView *)handle;
    [host removeFromSuperview];
}
