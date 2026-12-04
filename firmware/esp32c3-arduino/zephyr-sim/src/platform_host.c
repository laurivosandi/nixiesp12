/* Native-only adapter. Replace with RTC/SNTP and Zephyr settings on the MCU. */
#define _POSIX_C_SOURCE 200809L
#include "platform_host.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <unistd.h>

int64_t host_epoch_ms(void)
{
    struct timeval tv;
    gettimeofday(&tv, NULL);
    return (int64_t)tv.tv_sec*1000 + tv.tv_usec/1000;
}
void host_localtime(int64_t ms, const char *timezone, struct tm *local)
{
    static char current[96];
    if (strcmp(current, timezone)) {
        setenv("TZ", timezone, 1); tzset();
        snprintf(current, sizeof(current), "%s", timezone);
    }
    time_t sec=ms/1000;
    localtime_r(&sec, local);
}
const char *host_config_path(void)
{
    const char *path=getenv("NIXIE_CONFIG");
    return path && *path ? path : "nixie-sim.conf";
}
bool host_load_config(struct clock_config *c)
{
    FILE *f=fopen(host_config_path(), "r");
    if (!f) return false;
    struct clock_config v={0};
    int n=fscanf(f, "NIXIE_SIM_V1\n%d %d %d %d %d %d %d\n%95s\n%95s",
        &v.mode,&v.hour_format,&v.brightness,&v.night_brightness,&v.night_start,
        &v.night_end,&v.blend_ms,v.timezone,v.ntp_server);
    fclose(f);
    if (n!=9 || !clock_config_valid(&v)) return false;
    *c=v;
    return true;
}
bool host_save_config(const struct clock_config *c)
{
    char temp[1024];
    int n=snprintf(temp, sizeof(temp), "%s.tmp", host_config_path());
    if (n<0 || n>=(int)sizeof(temp)) return false;
    FILE *f=fopen(temp, "w");
    if (!f) return false;
    bool ok=fprintf(f, "NIXIE_SIM_V1\n%d %d %d %d %d %d %d\n%s\n%s\n",
        c->mode,c->hour_format,c->brightness,c->night_brightness,c->night_start,
        c->night_end,c->blend_ms,c->timezone,c->ntp_server)>0;
    if (fflush(f)!=0) ok=false;
    if (fsync(fileno(f))!=0) ok=false;
    if (fclose(f)!=0) ok=false;
    if (ok && rename(temp,host_config_path())==0) return true;
    remove(temp);
    return false;
}
