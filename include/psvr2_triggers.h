#ifndef PSVR2_TRIGGERS_H
#define PSVR2_TRIGGERS_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    PSVR2_HAND_BOTH  = 0,
    PSVR2_HAND_LEFT  = 1,
    PSVR2_HAND_RIGHT = 2
} psvr2_hand_t;

void* psvr2_create(void);
void  psvr2_destroy(void* ctx);
int   psvr2_rescan(void* ctx);
int   psvr2_init_feature05(void* ctx, int hand);

int psvr2_trigger_off(void* ctx, int hand);
int psvr2_trigger_feedback(void* ctx, int hand, uint8_t position, uint8_t strength);
int psvr2_trigger_weapon(void* ctx, int hand, uint8_t start_position, uint8_t end_position, uint8_t strength);
int psvr2_trigger_vibration(void* ctx, int hand, uint8_t position, uint8_t amplitude, uint8_t frequency);
int psvr2_trigger_bow(void* ctx, int hand, uint8_t start_position, uint8_t end_position, uint8_t strength, uint8_t snap_force);
int psvr2_trigger_raw(void* ctx, int hand, const uint8_t block_11[11]);

#ifdef __cplusplus
}
#endif

#endif /* PSVR2_TRIGGERS_H */
