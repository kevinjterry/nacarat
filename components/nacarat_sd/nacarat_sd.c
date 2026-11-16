#include "nacarat_sd.h"

#include "driver/sdmmc_host.h"
#include "esp_vfs_fat.h"
#include "sd_pwr_ctrl_by_on_chip_ldo.h"

// Mirrors Waveshare's BSP (esp32_p4_wifi6_touch_lcd_3_5 v2.0.2, bsp_sdcard_mount).
esp_err_t nacarat_sd_mount(const char *mount_point, int ldo_channel, sdmmc_card_t **card)
{
    const esp_vfs_fat_sdmmc_mount_config_t mount_config = {
        .format_if_mount_failed = false, // never wipe a card we can't read
        .max_files = 4,
        .allocation_unit_size = 64 * 1024,
    };

    sdmmc_host_t host = SDMMC_HOST_DEFAULT();
    host.slot = SDMMC_HOST_SLOT_0;
    host.max_freq_khz = SDMMC_FREQ_HIGHSPEED;

    sd_pwr_ctrl_ldo_config_t ldo_config = { .ldo_chan_id = ldo_channel };
    sd_pwr_ctrl_handle_t pwr_ctrl = NULL;
    esp_err_t err = sd_pwr_ctrl_new_on_chip_ldo(&ldo_config, &pwr_ctrl);
    if (err != ESP_OK) {
        return err;
    }
    host.pwr_ctrl_handle = pwr_ctrl;

    // Slot 0 uses dedicated IO MUX pins (GPIO39-44 on the P4), so none are listed here.
    const sdmmc_slot_config_t slot_config = {
        .cd = SDMMC_SLOT_NO_CD,
        .wp = SDMMC_SLOT_NO_WP,
        .width = 4,
        .flags = 0,
    };

    err = esp_vfs_fat_sdmmc_mount(mount_point, &host, &slot_config, &mount_config, card);
    if (err != ESP_OK) {
        sd_pwr_ctrl_del_on_chip_ldo(pwr_ctrl);
    }
    return err;
}

esp_err_t nacarat_sd_unmount(const char *mount_point, sdmmc_card_t *card)
{
    return esp_vfs_fat_sdcard_unmount(mount_point, card);
}
