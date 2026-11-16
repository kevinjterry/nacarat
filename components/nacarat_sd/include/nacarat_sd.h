// Tiny C helper for mounting the board's microSD card.
//
// ESP-IDF's SDMMC host setup is only available as C macros (SDMMC_HOST_DEFAULT), which
// Rust bindings can't use, so this wraps it in a plain function callable from Rust.
#pragma once

#include "esp_err.h"
#include "sdmmc_cmd.h"

#ifdef __cplusplus
extern "C" {
#endif

// Mounts the card on SDMMC slot 0 (4-bit, high speed) at `mount_point`, powering it
// from on-chip LDO channel `ldo_channel`. Never formats the card. On success `*card`
// describes the card; pass it to nacarat_sd_unmount().
esp_err_t nacarat_sd_mount(const char *mount_point, int ldo_channel, sdmmc_card_t **card);

esp_err_t nacarat_sd_unmount(const char *mount_point, sdmmc_card_t *card);

#ifdef __cplusplus
}
#endif
