//! `blurhash::encode` against woltapp's C encoder (blurhash-python 1.2.2).

use foxden_images::blurhash;
use foxden_images::blurhash::RgbPixels;

/// The test pattern both encoders hashed.
fn pattern(width: usize, height: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            data.push(u8::try_from((x * 7 + y * 3) % 256).expect("byte"));
            data.push(u8::try_from((x * x + 5 * y) % 256).expect("byte"));
            data.push(u8::try_from(((x * 13) ^ (y * 29)) % 256).expect("byte"));
        }
    }
    data
}

#[test]
fn hashes_match_the_reference_encoder() {
    let cases = [
        (32, 24, 1, 1, "00Hn,7"),
        (32, 24, 4, 3, "LlHn,714VZv$R.RlwJODS1smScoa"),
        (
            32,
            24,
            9,
            9,
            "|lHn,714VZv$NMxZTXspRBR.RlwJODt6S_nia6a}S1smScoaW=jZjIW:ocofWWjFj?WFocWVoLWEadaxj:W+oNWCocahj[oaWna[jYbLjFbZf6jcajbIj_a+j:bXe.jvbHoga}a$j@axjbbHf%e:ayayj[a~j?bEjYfSfk",
        ),
        (
            32,
            24,
            3,
            7,
            "ulHn,714VZR.RlwJS1smScofWWjFadaxj:oaWna[ajbIj_",
        ),
        (7, 40, 1, 1, "00ALb5"),
        (7, 40, 4, 3, "LeALb5W[WYtlDAaej?V]o?k8fPk9"),
        (
            7,
            40,
            9,
            9,
            "|eALb5W[WYtlWCtlV]tlV]DAaej?V]kAVvkAVvkAo?k8fPk9fPk8fQk9fQahf6fRf8fPa#fPayfPa[fifQfOfRfOfRfOfRj]fOfRfRfOfkfPfjfPabfOfRf5fRf5fPf4fPk9fOfSfkfPflfPfhfPaXfNfOf4fPf3fRf4fR",
        ),
        (
            7,
            40,
            3,
            7,
            "ueALb5W[WYDAaej?o?k8fPahf6fRa[fifQj]fOfRabfOfR",
        ),
    ];
    for (width, height, x, y, expected) in cases {
        let data = pattern(width, height);
        let hash = blurhash::encode(
            x,
            y,
            RgbPixels {
                width,
                height,
                data: &data,
            },
        );
        assert_eq!(hash, expected, "{width}x{height}, {x}x{y} components");
    }
}
