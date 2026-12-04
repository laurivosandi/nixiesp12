#ifndef CLOCK_MODEL_H
#define CLOCK_MODEL_H
#include <stdbool.h>
#include <stdint.h>
#include <time.h>

struct clock_config {
    int mode; /* 1 time, 2 date, 3 alternating */
    int hour_format;
    int brightness;
    int night_brightness;
    int night_start;
    int night_end; /* equal hours disable night mode */
    int blend_ms;
    char timezone[96];
    char ntp_server[96];
};
struct clock_frame {
    char digits[7];
    unsigned colons; /* bit 0 bottom pair, bit 1 top pair */
    int brightness;
    bool date, stale, dimmed;
    uint64_t state;
};
struct clock_transition {
    struct clock_frame from, to;
    int64_t started_ms;
    bool initialized;
};
struct clock_config clock_defaults(void);
bool clock_config_valid(const struct clock_config *c);
bool clock_is_night(int hour, int start, int end);
struct clock_frame clock_render(const struct clock_config *c, const struct tm *local,
                               int64_t epoch_ms, bool stale);
int clock_transition_update(struct clock_transition *t, struct clock_frame frame,
                            int64_t now_ms, int duration_ms);
#endif
