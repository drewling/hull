#include <os/log.h>
#include <os/signpost.h>

void hull_emit_usable_shell_ready(void) {
    os_log_t log = os_log_create("com.hull.desktop", OS_LOG_CATEGORY_POINTS_OF_INTEREST);
    if (os_signpost_enabled(log)) {
        os_signpost_event_emit(log, OS_SIGNPOST_ID_EXCLUSIVE, "hull.usable_shell_ready");
    }
}
