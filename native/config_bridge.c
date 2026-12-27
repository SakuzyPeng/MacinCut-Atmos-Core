// A synchronous, allocation-local ABI. GPAC receives a single validated raw AU.
// No GPAC-owned memory or C struct crosses the public boundary.
#include <gpac/avparse.h>
#include <gpac/version.h>
#include <stdint.h>
#include <string.h>
#if defined(_WIN32)
#define API __declspec(dllexport)
#else
#define API __attribute__((visibility("default")))
#endif

API uint32_t macincut_config_abi(void) {
    return gf_gpac_abi_major() == GPAC_VERSION_MAJOR ? 1u : 0u;
}

static GF_Err ac4_config(const u8 *au, u32 size, u8 **dsi, u32 *length) {
    GF_AC4Config config = {0};
    GF_BitStream *bits = gf_bs_new(au, size, GF_BITSTREAM_READ);
    if (!bits) return GF_OUT_OF_MEM;
    GF_Err err = GF_NON_COMPLIANT_BITSTREAM;
    if (gf_ac4_parser_bs(bits, &config, GF_TRUE, GF_FALSE) &&
        config.header_size + config.frame_size + config.crc_size == size)
        err = gf_odf_ac4_cfg_write(&config, dsi, length);
    gf_bs_del(bits);
    gf_odf_ac4_cfg_clean_list(&config);
    return err;
}

static GF_Err ec3_config(const u8 *au, u32 size, u8 **dsi, u32 *length) {
    // The next independent substream header terminates the D0 set in GPAC.
    // This lookahead is only used by the parser and never written to the file.
    const u32 header = 6;
    GF_AC3Config config = {0};
    u32 pos = 0;
    u8 *buf = gf_malloc(size + header);
    if (!buf) return GF_OUT_OF_MEM;
    memcpy(buf, au, size);
    memcpy(buf + size, au, header);
    GF_Err err = GF_NON_COMPLIANT_BITSTREAM;
    if (gf_eac3_parser(buf, size + header, &pos, &config, GF_TRUE) &&
        !pos && config.is_ec3 && config.framesize == size)
        err = gf_odf_ac3_cfg_write(&config, dsi, length);
    gf_free(buf);
    return err;
}

API int32_t macincut_config_v1(uint32_t codec, const uint8_t *au, uint32_t size,
                              uint8_t *dst, uint32_t cap, uint32_t *written) {
    if (!au || !dst || !written || size < 6 || size > (1u<<24)+9 || codec > 1)
        return GF_BAD_PARAM;
    GF_Err err = gf_sys_init(GF_MemTrackerNone, "0");
    if (err) return err;
    u8 *data = NULL;
    u32 len = 0;
    err = codec == 0 ? ac4_config(au, size, &data, &len)
                     : ec3_config(au, size, &data, &len);
    if (!err && (!data || !len || len > cap)) err = GF_NON_COMPLIANT_BITSTREAM;
    if (!err) {
        memcpy(dst, data, len);
        *written = len;
    }
    if (data) gf_free(data);
    gf_sys_close();
    return err;
}
