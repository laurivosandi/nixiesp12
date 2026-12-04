#include <zephyr/kernel.h>
#include <zephyr/net/http/server.h>
#include <zephyr/net/http/service.h>
#include <zephyr/data/json.h>
#include <zephyr/sys/util.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <inttypes.h>
#include "clock_model.h"
#include "platform_host.h"

K_MUTEX_DEFINE(state_lock);
K_MSGQ_DEFINE(config_queue, sizeof(struct clock_config), 1, 4);
static struct clock_config active_config;
static struct clock_transition transition;
static struct {
    struct clock_transition display;
    int mix;
    int64_t epoch_ms, uptime_ms;
    uint64_t frames, missed;
    bool stale;
} snapshot;
static int64_t override_seconds;
static bool force_stale;
static bool save_pending, save_failed;
static uint32_t config_version, applied_version;

static void display_task(void *a, void *b, void *c)
{
    int64_t next=k_uptime_get();
    for (;;) {
        struct clock_config cfg;
        int64_t fixed;
        bool stale;
        uint32_t version;
        k_mutex_lock(&state_lock, K_FOREVER);
        cfg=active_config; fixed=override_seconds; stale=force_stale; version=config_version;
        k_mutex_unlock(&state_lock);
        int64_t now=k_uptime_get();
        int64_t epoch=fixed ? fixed*1000 : host_epoch_ms();
        struct tm local;
        host_localtime(epoch, cfg.timezone, &local);
        struct clock_frame frame=clock_render(&cfg, &local, epoch, stale);
        int mix=clock_transition_update(&transition, frame, now, cfg.blend_ms);
        k_mutex_lock(&state_lock, K_FOREVER);
        snapshot.display=transition; snapshot.mix=mix; snapshot.epoch_ms=epoch;
        snapshot.uptime_ms=now; snapshot.stale=stale; snapshot.frames++;
        if (now>next+20) snapshot.missed++;
        applied_version=version;
        k_mutex_unlock(&state_lock);
        next+=20;
        if (next<=now) next=now+20;
        k_sleep(K_TIMEOUT_ABS_MS(next));
    }
}
static void config_task(void *a, void *b, void *c)
{
    struct clock_config cfg;
    for (;;) {
        k_msgq_get(&config_queue, &cfg, K_FOREVER);
        bool saved=host_save_config(&cfg);
        k_mutex_lock(&state_lock, K_FOREVER);
        /* Failed saves do not replace the active configuration. */
        if (saved) { active_config=cfg; config_version++; }
        save_failed=!saved; save_pending=false;
        k_mutex_unlock(&state_lock);
    }
}
K_THREAD_DEFINE(display_thread, 8192, display_task, NULL, NULL, NULL, 5, 0, SYS_FOREVER_MS);
K_THREAD_DEFINE(config_thread, 8192, config_task, NULL, NULL, NULL, 10, 0, SYS_FOREVER_MS);

static const unsigned char index_html[]={
#include "index.html.inc"
};
static const unsigned char app_js[]={
#include "app.js.inc"
};
static const unsigned char style_css[]={
#include "style.css.inc"
};
#define STATIC_RESOURCE(name, mime, data) \
    static struct http_resource_detail_static name={ \
        .common={.type=HTTP_RESOURCE_TYPE_STATIC,.bitmask_of_supported_http_methods=BIT(HTTP_GET), \
        .content_type=mime},.static_data=data,.static_data_len=sizeof(data)}
STATIC_RESOURCE(index_resource, "text/html; charset=utf-8", index_html);
STATIC_RESOURCE(js_resource, "text/javascript; charset=utf-8", app_js);
STATIC_RESOURCE(css_resource, "text/css; charset=utf-8", style_css);

struct incoming_config {
    int mode,hour_format,brightness,night_brightness,night_start,night_end,blend_ms;
    char *timezone,*ntp_server;
};
static const struct json_obj_descr config_descr[]={
    JSON_OBJ_DESCR_PRIM(struct incoming_config,mode,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,hour_format,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,brightness,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,night_brightness,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,night_start,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,night_end,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,blend_ms,JSON_TOK_NUMBER),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,timezone,JSON_TOK_STRING),
    JSON_OBJ_DESCR_PRIM(struct incoming_config,ntp_server,JSON_TOK_STRING),
};
struct simulation { int64_t epoch_seconds; bool stale; };
static const struct json_obj_descr simulation_descr[]={
    JSON_OBJ_DESCR_PRIM(struct simulation,epoch_seconds,JSON_TOK_INT64),
    JSON_OBJ_DESCR_PRIM(struct simulation,stale,JSON_TOK_TRUE),
};
struct endpoint { int kind; size_t used; bool overflow; char input[1024],output[3072]; };
static struct endpoint config_endpoint={.kind=1}, status_endpoint={.kind=2},
    metrics_endpoint={.kind=3}, simulation_endpoint={.kind=4};
static const struct http_header no_cache[]={ {.name="Cache-Control",.value="no-store"} };

static int api_handler(struct http_client_ctx *client, enum http_transaction_status status,
    const struct http_request_ctx *request, struct http_response_ctx *response, void *data)
{
    struct endpoint *e=data;
    if (status==HTTP_SERVER_TRANSACTION_ABORTED || status==HTTP_SERVER_TRANSACTION_COMPLETE) {
        e->used=0; e->overflow=false; return 0;
    }
    if (request->data_len) {
        if (e->used+request->data_len>=sizeof(e->input)) e->overflow=true;
        else if (!e->overflow) {
            memcpy(e->input+e->used,request->data,request->data_len); e->used+=request->data_len;
        }
    }
    if (status!=HTTP_SERVER_REQUEST_DATA_FINAL) return 0;
    e->input[e->used]=0;
    response->status=HTTP_200_OK;
    response->headers=no_cache; response->header_count=ARRAY_SIZE(no_cache);
    if (e->overflow) {
        response->status=HTTP_413_PAYLOAD_TOO_LARGE;
        strcpy(e->output,"{\"error\":\"Request body exceeds 1023 bytes\"}");
        goto reply;
    }
    if (e->kind==1 && client->method==HTTP_PUT) {
        struct incoming_config in={0};
        int64_t parsed=json_obj_parse(e->input,e->used,config_descr,ARRAY_SIZE(config_descr),&in);
        if (parsed!=BIT_MASK(ARRAY_SIZE(config_descr)) || !in.timezone || !in.ntp_server ||
            strlen(in.timezone)>=96 || strlen(in.ntp_server)>=96) goto invalid;
        struct clock_config cfg={.mode=in.mode,.hour_format=in.hour_format,.brightness=in.brightness,
            .night_brightness=in.night_brightness,.night_start=in.night_start,.night_end=in.night_end,
            .blend_ms=in.blend_ms};
        strcpy(cfg.timezone,in.timezone); strcpy(cfg.ntp_server,in.ntp_server);
        if (!clock_config_valid(&cfg)) goto invalid;
        k_mutex_lock(&state_lock,K_FOREVER);
        if (save_pending) {
            k_mutex_unlock(&state_lock); response->status=HTTP_409_CONFLICT;
            strcpy(e->output,"{\"error\":\"A save is already pending\"}"); goto reply;
        }
        save_pending=true; save_failed=false;
        uint32_t requested_version=config_version+1;
        k_mutex_unlock(&state_lock);
        k_msgq_put(&config_queue,&cfg,K_NO_WAIT);
        response->status=HTTP_202_ACCEPTED;
        snprintf(e->output,sizeof(e->output),"{\"pending\":true,\"version\":%u}",requested_version);
        goto reply;
    }
    if (e->kind==4 && client->method==HTTP_PUT) {
        struct simulation sim={0};
        if (json_obj_parse(e->input,e->used,simulation_descr,ARRAY_SIZE(simulation_descr),&sim)!=3 ||
            sim.epoch_seconds<0 || sim.epoch_seconds>4102444800LL) goto invalid;
        k_mutex_lock(&state_lock,K_FOREVER);
        override_seconds=sim.epoch_seconds; force_stale=sim.stale;
        k_mutex_unlock(&state_lock);
        strcpy(e->output,"{\"ok\":true}"); goto reply;
    }
    k_mutex_lock(&state_lock,K_FOREVER);
    if (e->kind==1) {
        struct clock_config *c=&active_config;
        /* Validation restricts strings to characters needing no JSON escaping. */
        snprintf(e->output,sizeof(e->output),
            "{\"mode\":%d,\"hour_format\":%d,\"brightness\":%d,\"night_brightness\":%d,"
            "\"night_start\":%d,\"night_end\":%d,\"blend_ms\":%d,\"timezone\":\"%s\",\"ntp_server\":\"%s\"}",
            c->mode,c->hour_format,c->brightness,c->night_brightness,c->night_start,c->night_end,
            c->blend_ms,c->timezone,c->ntp_server);
    } else if (e->kind==2) {
        struct clock_frame *f=&snapshot.display.to,*p=&snapshot.display.from;
        snprintf(e->output,sizeof(e->output),
            "{\"digits\":\"%s\",\"previous_digits\":\"%s\",\"colons\":%u,\"previous_colons\":%u,"
            "\"mix\":%d,\"brightness\":%d,\"dimmed\":%s,\"date\":%s,\"stale\":%s,"
            "\"state\":\"%012" PRIx64 "\",\"epoch_ms\":%" PRId64 ",\"uptime_ms\":%" PRId64 ","
            "\"frames\":%" PRIu64 ",\"missed_frames\":%" PRIu64 ",\"save_pending\":%s,"
            "\"save_failed\":%s,\"config_version\":%u,\"applied_version\":%u,\"fixed_time\":%s,"
            "\"time_source\":\"host\",\"network\":\"localhost\"}",
            f->digits,p->digits,f->colons,p->colons,snapshot.mix,f->brightness,
            f->dimmed?"true":"false",f->date?"true":"false",snapshot.stale?"true":"false",
            f->state,snapshot.epoch_ms,snapshot.uptime_ms,snapshot.frames,snapshot.missed,
            save_pending?"true":"false",save_failed?"true":"false",config_version,applied_version,
            override_seconds?"true":"false");
    } else if (e->kind==3) {
        snprintf(e->output,sizeof(e->output),
            "# HELP nixie_uptime_seconds Simulated kernel uptime.\n# TYPE nixie_uptime_seconds gauge\n"
            "nixie_uptime_seconds %.3f\n"
            "# TYPE nixie_display_frames_total counter\nnixie_display_frames_total %" PRIu64 "\n"
            "# TYPE nixie_display_deadline_misses_total counter\nnixie_display_deadline_misses_total %" PRIu64 "\n"
            "# TYPE nixie_display_brightness_percent gauge\nnixie_display_brightness_percent %d\n"
            "# TYPE nixie_time_stale gauge\nnixie_time_stale %d\n"
            "# TYPE nixie_config_save_failed gauge\nnixie_config_save_failed %d\n"
            "# TYPE nixie_build_info gauge\nnixie_build_info{platform=\"zephyr_native_sim\"} 1\n",
            snapshot.uptime_ms/1000.0,snapshot.frames,snapshot.missed,snapshot.display.to.brightness,
            snapshot.stale,save_failed);
    }
    k_mutex_unlock(&state_lock);
    goto reply;
invalid:
    response->status=HTTP_400_BAD_REQUEST;
    strcpy(e->output,"{\"error\":\"Invalid or incomplete settings\"}");
reply:
    response->body=(uint8_t *)e->output; response->body_len=strlen(e->output);
    response->final_chunk=true;
    return 0;
}
#define API_RESOURCE(name, context, methods, mime) \
    static struct http_resource_detail_dynamic name={ \
        .common={.type=HTTP_RESOURCE_TYPE_DYNAMIC,.bitmask_of_supported_http_methods=methods, \
        .content_type=mime},.cb=api_handler,.user_data=&context}
API_RESOURCE(config_resource,config_endpoint,BIT(HTTP_GET)|BIT(HTTP_PUT),"application/json");
API_RESOURCE(status_resource,status_endpoint,BIT(HTTP_GET),"application/json");
API_RESOURCE(metrics_resource,metrics_endpoint,BIT(HTTP_GET),"text/plain; version=0.0.4; charset=utf-8");
API_RESOURCE(simulation_resource,simulation_endpoint,BIT(HTTP_PUT),"application/json");
static uint16_t port=8080;
HTTP_SERVICE_DEFINE(clock_service,"127.0.0.1",&port,12,12,NULL,NULL,NULL);
HTTP_RESOURCE_DEFINE(index_route,clock_service,"/",&index_resource);
HTTP_RESOURCE_DEFINE(js_route,clock_service,"/app.js",&js_resource);
HTTP_RESOURCE_DEFINE(css_route,clock_service,"/style.css",&css_resource);
HTTP_RESOURCE_DEFINE(config_route,clock_service,"/api/config",&config_resource);
HTTP_RESOURCE_DEFINE(status_route,clock_service,"/api/status",&status_resource);
HTTP_RESOURCE_DEFINE(metrics_route,clock_service,"/metrics",&metrics_resource);
HTTP_RESOURCE_DEFINE(simulation_route,clock_service,"/api/simulation",&simulation_resource);

int main(void)
{
    const char *port_env=getenv("NIXIE_PORT");
    if (port_env) {
        char *end;
        long selected=strtol(port_env,&end,10);
        if (!*port_env || *end || selected<1024 || selected>65535) {
            printf("NIXIE_PORT must be an integer between 1024 and 65535\n");
            return 1;
        }
        port=(uint16_t)selected;
    }
    active_config=clock_defaults();
    bool loaded=host_load_config(&active_config);
    config_version=1;
    k_thread_start(display_thread); k_thread_start(config_thread);
    int rc=http_server_start();
    printf("Nixie native simulator: http://127.0.0.1:%u (HTTP start: %d)\n",port,rc);
    printf("Configuration: %s (%s)\n",host_config_path(),loaded?"loaded":"defaults");
    printf("Host wall clock; simulated output; no GPIO, RMT or Wi-Fi radio.\n");
    return rc;
}
