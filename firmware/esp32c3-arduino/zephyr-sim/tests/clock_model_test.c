#include "clock_model.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    struct clock_config c=clock_defaults();
    assert(clock_config_valid(&c));
    assert(clock_is_night(23,22,6));
    assert(clock_is_night(5,22,6));
    assert(!clock_is_night(6,22,6));
    assert(clock_is_night(13,9,17));
    assert(!clock_is_night(8,9,17));
    assert(!clock_is_night(13,9,9));
    struct tm tm={.tm_year=126,.tm_mon=10,.tm_mday=6,.tm_hour=0,.tm_min=5,.tm_sec=9};
    c.hour_format=12;
    struct clock_frame f=clock_render(&c,&tm,9000,false);
    assert(!strcmp(f.digits,"120509"));
    assert(f.brightness==15 && f.dimmed);
    tm.tm_hour=12;
    f=clock_render(&c,&tm,9000,false);
    assert(!strcmp(f.digits,"120509") && !f.dimmed);
    c.hour_format=24;tm.tm_hour=23;tm.tm_min=59;tm.tm_sec=59;
    f=clock_render(&c,&tm,59000,false);
    assert(!strcmp(f.digits,"235959"));
    c.mode=2;
    f=clock_render(&c,&tm,59500,false);
    assert(!strcmp(f.digits,"261106") && f.colons==1);
    f=clock_render(&c,&tm,59500,true);
    assert(!strcmp(f.digits,"      ") && f.state==0x787878787878ULL);
    tm.tm_year=124;tm.tm_mon=1;tm.tm_mday=29;
    f=clock_render(&c,&tm,59000,false);
    assert(!strcmp(f.digits,"240229"));
    c.mode=3;
    assert(!clock_render(&c,&tm,9000,false).date);
    assert(clock_render(&c,&tm,10000,false).date);
    assert(!clock_render(&c,&tm,20000,false).date);
    c.night_start=c.night_end=0;c.mode=1;
    struct clock_transition t={0};
    f=clock_render(&c,&tm,59000,false);
    assert(clock_transition_update(&t,f,0,200)==1000);
    tm.tm_sec=0;f=clock_render(&c,&tm,60000,false);
    assert(clock_transition_update(&t,f,1000,200)==0);
    assert(clock_transition_update(&t,f,1100,200)==500);
    assert(clock_transition_update(&t,f,1200,200)==1000);
    assert(clock_transition_update(&t,f,1200,0)==1000);
    c.hour_format=0;assert(!clock_config_valid(&c));c.hour_format=24;
    c.brightness=101;assert(!clock_config_valid(&c));c.brightness=100;
    strcpy(c.timezone,"bad\"value");assert(!clock_config_valid(&c));
    puts("Clock model: schedule boundaries, midnight/noon, date, stale time, blank encoding, alternation, blending and validation passed.");
}
