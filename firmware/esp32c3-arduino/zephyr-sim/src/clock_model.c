#include "clock_model.h"
#include <stdio.h>
#include <string.h>
#include <ctype.h>

struct clock_config clock_defaults(void)
{
    return (struct clock_config){.mode=1, .hour_format=24, .brightness=100,
        .night_brightness=15, .night_start=22, .night_end=6, .blend_ms=200,
        .timezone="EET-2EEST,M3.5.0/3,M10.5.0/4", .ntp_server="ee.pool.ntp.org"};
}
static bool valid_text(const char *s, size_t cap, bool tz)
{
    size_t n = 0;
    while (n < cap && s[n]) n++;
    if (!n || n == cap) return false;
    for (size_t i=0; i<n; i++) {
        unsigned char ch = (unsigned char)s[i];
        if (!isalnum(ch) && !strchr(tz ? "_+-,:./<>" : "-.", ch)) return false;
    }
    return true;
}
bool clock_config_valid(const struct clock_config *c)
{
    return c->mode>=1 && c->mode<=3 && (c->hour_format==12 || c->hour_format==24)
        && c->brightness>=0 && c->brightness<=100
        && c->night_brightness>=0 && c->night_brightness<=100
        && c->night_start>=0 && c->night_start<=23 && c->night_end>=0 && c->night_end<=23
        && c->blend_ms>=0 && c->blend_ms<=400
        && valid_text(c->timezone, sizeof(c->timezone), true)
        && valid_text(c->ntp_server, sizeof(c->ntp_server), false);
}
bool clock_is_night(int hour, int start, int end)
{
    if (start == end) return false;
    return start < end ? hour >= start && hour < end : hour >= start || hour < end;
}
struct clock_frame clock_render(const struct clock_config *c, const struct tm *local,
                               int64_t epoch_ms, bool stale)
{
    struct clock_frame f = {0};
    int64_t sec = epoch_ms / 1000;
    bool phase = (epoch_ms % 1000) < 500;
    f.date = c->mode==2 || (c->mode==3 && sec%20>=10);
    f.stale = stale;
    f.dimmed = clock_is_night(local->tm_hour, c->night_start, c->night_end);
    f.brightness = f.dimmed ? c->night_brightness : c->brightness;
    int a, b, d;
    if (f.date) {
        a=(local->tm_year+1900)%100; b=local->tm_mon+1; d=local->tm_mday;
    } else {
        a=local->tm_hour; b=local->tm_min; d=local->tm_sec;
        if (c->hour_format==12) { a%=12; if (!a) a=12; }
    }
    f.digits[0]='0'+a/10; f.digits[1]='0'+a%10;
    f.digits[2]='0'+b/10; f.digits[3]='0'+b%10;
    f.digits[4]='0'+d/10; f.digits[5]='0'+d%10;
    f.colons = f.date ? 1 : (phase ? 3 : 0);
    if (stale) {
        f.colons = phase ? 3 : 0;
        if (!phase) memcpy(f.digits, "      ", 6);
    }
    static const unsigned code[10] = {11,9,12,8,0,4,1,3,2,10};
    for (int i=0; i<6; i++) {
        unsigned digit = f.digits[i]==' ' ? 15 : code[f.digits[i]-'0'];
        f.state |= (uint64_t)(digit<<3) << (8*(5-i));
    }
    if (f.colons&1) f.state |= (1ULL<<33) | (1ULL<<17);
    if (f.colons&2) f.state |= (1ULL<<34) | (1ULL<<18);
    return f;
}
int clock_transition_update(struct clock_transition *t, struct clock_frame frame,
                            int64_t now_ms, int duration_ms)
{
    if (!t->initialized) {
        t->from=t->to=frame; t->initialized=true; t->started_ms=now_ms-duration_ms;
    } else if (frame.state != t->to.state) {
        t->from=t->to; t->to=frame; t->started_ms=now_ms;
    }
    t->to=frame;
    int64_t elapsed=now_ms-t->started_ms;
    /* Preserve existing firmware policy: dimming takes precedence over blending. */
    if (frame.dimmed || duration_ms==0 || elapsed>=duration_ms) return 1000;
    return elapsed<=0 ? 0 : (int)(elapsed*1000/duration_ms);
}
