#ifndef HIVE_P2P_H
#define HIVE_P2P_H

#include <stddef.h>

int hive_p2p_start(const char *state_dir, const char *endpoint_id, char *err_buf, size_t err_len);
int hive_p2p_port(void);
void hive_p2p_stop(void);

#endif
