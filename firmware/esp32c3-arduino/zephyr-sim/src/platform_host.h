#ifndef PLATFORM_HOST_H
#define PLATFORM_HOST_H
#include "clock_model.h"
int64_t host_epoch_ms(void);
void host_localtime(int64_t ms, const char *timezone, struct tm *local);
bool host_load_config(struct clock_config *config);
bool host_save_config(const struct clock_config *config);
const char *host_config_path(void);
#endif
