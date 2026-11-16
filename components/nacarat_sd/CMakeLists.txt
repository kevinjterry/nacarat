idf_component_register(
    SRCS "nacarat_sd.c"
    INCLUDE_DIRS "include"
    REQUIRES fatfs sdmmc esp_driver_sdmmc
)
