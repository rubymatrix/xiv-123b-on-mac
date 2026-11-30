/*
 * Blowfish for xiv_args.c on systems without CommonCrypto (Android).
 * ECB over whole 8-byte blocks with big-endian halves, the same as
 * CommonCrypto's kCCAlgorithmBlowfish with kCCOptionECBMode.
 */
#pragma once
#include <stddef.h>
#include <stdint.h>

typedef struct Blowfish {
	uint32_t p[18], s[4][256];
} Blowfish;

void blowfish_init(Blowfish *b, const uint8_t *key, size_t n);
/* Encrypts in place. n must be a multiple of 8. */
void blowfish_ecb_encrypt(const Blowfish *b, uint8_t *data, size_t n);
