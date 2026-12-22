#import <dispatch/dispatch.h>
#import <os/log.h>

void hull_log_timing(const char *stage, uint64_t turn, uint64_t milliseconds) {
    static os_log_t log;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        log = os_log_create("com.hull.desktop.app", "Timing");
    });
    os_log(log, "turn=%{public}llu stage=%{public}s ms=%{public}llu", turn, stage, milliseconds);
}
