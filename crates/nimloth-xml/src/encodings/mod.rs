//! Encodings other than UTF-8 and UTF-16: UTF-32, those with one byte for each
//! character, and those of East Asia (`multibyte.rs`).
//!
//! The tables here are those that the Unicode Consortium publishes for the parts of
//! ISO 8859 and the code pages (`MAPPINGS` on unicode.org). Bytes without a
//! character are an error, not a replacement.

mod multibyte;
mod tables;

/// The names of an encoding, and the characters of the last bytes up to 0xFF.
/// The bytes before them are the code points. U+FFFD stands for none.
#[rustfmt::skip]
const TABLES: &[(&[&str], &str)] = &[
    (&["ISO-8859-2", "LATIN2", "L2"],
        "\u{A0}Ą˘Ł¤ĽŚ§¨ŠŞŤŹ\u{AD}ŽŻ\
         °ą˛ł´ľśˇ¸šşťź˝žż\
         ŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎ\
         ĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢß\
         ŕáâăäĺćçčéęëěíîď\
         đńňóôőö÷řůúűüýţ˙"),
    (&["ISO-8859-3", "LATIN3", "L3"],
        "\u{A0}Ħ˘£¤\u{FFFD}Ĥ§¨İŞĞĴ\u{AD}\u{FFFD}Ż\
         °ħ²³´µĥ·¸ışğĵ½\u{FFFD}ż\
         ÀÁÂ\u{FFFD}ÄĊĈÇÈÉÊËÌÍÎÏ\
         \u{FFFD}ÑÒÓÔĠÖ×ĜÙÚÛÜŬŜß\
         àáâ\u{FFFD}äċĉçèéêëìíîï\
         \u{FFFD}ñòóôġö÷ĝùúûüŭŝ˙"),
    (&["ISO-8859-4", "LATIN4", "L4"],
        "\u{A0}ĄĸŖ¤ĨĻ§¨ŠĒĢŦ\u{AD}Ž¯\
         °ą˛ŗ´ĩļˇ¸šēģŧŊžŋ\
         ĀÁÂÃÄÅÆĮČÉĘËĖÍÎĪ\
         ĐŅŌĶÔÕÖ×ØŲÚÛÜŨŪß\
         āáâãäåæįčéęëėíîī\
         đņōķôõö÷øųúûüũū˙"),
    (&["ISO-8859-5", "CYRILLIC"],
        "\u{A0}ЁЂЃЄЅІЇЈЉЊЋЌ\u{AD}ЎЏ\
         АБВГДЕЖЗИЙКЛМНОП\
         РСТУФХЦЧШЩЪЫЬЭЮЯ\
         абвгдежзийклмноп\
         рстуфхцчшщъыьэюя\
         №ёђѓєѕіїјљњћќ§ўџ"),
    (&["ISO-8859-6", "ISO-8859-6-E", "ISO-8859-6-I", "ARABIC"],
        "\u{A0}\u{FFFD}\u{FFFD}\u{FFFD}¤\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}،\u{AD}\u{FFFD}\u{FFFD}\
         \u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{61B}\u{FFFD}\u{FFFD}\u{FFFD}\u{61F}\
         \u{FFFD}\u{621}\u{622}\u{623}\u{624}\u{625}\u{626}\u{627}\u{628}\u{629}\u{62A}\u{62B}\u{62C}\u{62D}\u{62E}\u{62F}\
         \u{630}\u{631}\u{632}\u{633}\u{634}\u{635}\u{636}\u{637}\u{638}\u{639}\u{63A}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{640}\u{641}\u{642}\u{643}\u{644}\u{645}\u{646}\u{647}\u{648}\u{649}\u{64A}\u{64B}\u{64C}\u{64D}\u{64E}\u{64F}\
         \u{650}\u{651}\u{652}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
    (&["ISO-8859-7", "GREEK"],
        "\u{A0}‘’£€₯¦§¨©ͺ«¬\u{AD}\u{FFFD}―\
         °±²³΄΅Ά·ΈΉΊ»Ό½ΎΏ\
         ΐΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟ\
         ΠΡ\u{FFFD}ΣΤΥΦΧΨΩΪΫάέήί\
         ΰαβγδεζηθικλμνξο\
         πρςστυφχψωϊϋόύώ\u{FFFD}"),
    (&["ISO-8859-8", "ISO-8859-8-E", "ISO-8859-8-I", "HEBREW"],
        "\u{A0}\u{FFFD}¢£¤¥¦§¨©×«¬\u{AD}®¯\
         °±²³´µ¶·¸¹÷»¼½¾\u{FFFD}\
         \u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}‗\
         \u{5D0}\u{5D1}\u{5D2}\u{5D3}\u{5D4}\u{5D5}\u{5D6}\u{5D7}\u{5D8}\u{5D9}\u{5DA}\u{5DB}\u{5DC}\u{5DD}\u{5DE}\u{5DF}\
         \u{5E0}\u{5E1}\u{5E2}\u{5E3}\u{5E4}\u{5E5}\u{5E6}\u{5E7}\u{5E8}\u{5E9}\u{5EA}\u{FFFD}\u{FFFD}\u{200E}\u{200F}\u{FFFD}"),
    (&["ISO-8859-9", "LATIN5", "L5"],
        "ĞÑÒÓÔÕÖ×ØÙÚÛÜİŞß\
         àáâãäåæçèéêëìíîï\
         ğñòóôõö÷øùúûüışÿ"),
    (&["ISO-8859-10", "LATIN6", "L6"],
        "\u{A0}ĄĒĢĪĨĶ§ĻĐŠŦŽ\u{AD}ŪŊ\
         °ąēģīĩķ·ļđšŧž―ūŋ\
         ĀÁÂÃÄÅÆĮČÉĘËĖÍÎÏ\
         ÐŅŌÓÔÕÖŨØŲÚÛÜÝÞß\
         āáâãäåæįčéęëėíîï\
         ðņōóôõöũøųúûüýþĸ"),
    (&["ISO-8859-11"],
        "\u{A0}กขฃคฅฆงจฉชซฌญฎฏ\
         ฐฑฒณดตถทธนบปผฝพฟ\
         ภมยรฤลฦวศษสหฬอฮฯ\
         ะ\u{E31}าำ\u{E34}\u{E35}\u{E36}\u{E37}\u{E38}\u{E39}\u{E3A}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}฿\
         เแโใไๅๆ\u{E47}\u{E48}\u{E49}\u{E4A}\u{E4B}\u{E4C}\u{E4D}\u{E4E}๏\
         ๐๑๒๓๔๕๖๗๘๙๚๛\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
    (&["TIS-620"],
        "\u{FFFD}กขฃคฅฆงจฉชซฌญฎฏ\
         ฐฑฒณดตถทธนบปผฝพฟ\
         ภมยรฤลฦวศษสหฬอฮฯ\
         ะ\u{E31}าำ\u{E34}\u{E35}\u{E36}\u{E37}\u{E38}\u{E39}\u{E3A}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}฿\
         เแโใไๅๆ\u{E47}\u{E48}\u{E49}\u{E4A}\u{E4B}\u{E4C}\u{E4D}\u{E4E}๏\
         ๐๑๒๓๔๕๖๗๘๙๚๛\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
    (&["ISO-8859-13"],
        "\u{A0}”¢£¤„¦§Ø©Ŗ«¬\u{AD}®Æ\
         °±²³“µ¶·ø¹ŗ»¼½¾æ\
         ĄĮĀĆÄÅĘĒČÉŹĖĢĶĪĻ\
         ŠŃŅÓŌÕÖ×ŲŁŚŪÜŻŽß\
         ąįāćäåęēčéźėģķīļ\
         šńņóōõö÷ųłśūüżž’"),
    (&["ISO-8859-14", "LATIN8", "L8"],
        "\u{A0}Ḃḃ£ĊċḊ§Ẁ©ẂḋỲ\u{AD}®Ÿ\
         ḞḟĠġṀṁ¶ṖẁṗẃṠỳẄẅṡ\
         ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏ\
         ŴÑÒÓÔÕÖṪØÙÚÛÜÝŶß\
         àáâãäåæçèéêëìíîï\
         ŵñòóôõöṫøùúûüýŷÿ"),
    (&["ISO-8859-15", "LATIN-9"],
        "\u{A0}¡¢£€¥Š§š©ª«¬\u{AD}®¯\
         °±²³Žµ¶·ž¹º»ŒœŸ¿\
         ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏ\
         ÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞß\
         àáâãäåæçèéêëìíîï\
         ðñòóôõö÷øùúûüýþÿ"),
    (&["ISO-8859-16", "LATIN10", "L10"],
        "\u{A0}ĄąŁ€„Š§š©Ș«Ź\u{AD}źŻ\
         °±ČłŽ”¶·žčș»ŒœŸż\
         ÀÁÂĂÄĆÆÇÈÉÊËÌÍÎÏ\
         ĐŃÒÓÔŐÖŚŰÙÚÛÜĘȚß\
         àáâăäćæçèéêëìíîï\
         đńòóôőöśűùúûüęțÿ"),
    (&["WINDOWS-1250", "CP1250"],
        "€\u{FFFD}‚\u{FFFD}„…†‡\u{FFFD}‰Š‹ŚŤŽŹ\
         \u{FFFD}‘’“”•–—\u{FFFD}™š›śťžź\
         \u{A0}ˇ˘Ł¤Ą¦§¨©Ş«¬\u{AD}®Ż\
         °±˛ł´µ¶·¸ąş»Ľ˝ľż\
         ŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎ\
         ĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢß\
         ŕáâăäĺćçčéęëěíîď\
         đńňóôőö÷řůúűüýţ˙"),
    (&["WINDOWS-1251", "CP1251"],
        "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏ\
         ђ‘’“”•–—\u{FFFD}™љ›њќћџ\
         \u{A0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{AD}®Ї\
         °±Ііґµ¶·ё№є»јЅѕї\
         АБВГДЕЖЗИЙКЛМНОП\
         РСТУФХЦЧШЩЪЫЬЭЮЯ\
         абвгдежзийклмноп\
         рстуфхцчшщъыьэюя"),
    (&["WINDOWS-1252", "CP1252"],
        "€\u{FFFD}‚ƒ„…†‡ˆ‰Š‹Œ\u{FFFD}Ž\u{FFFD}\
         \u{FFFD}‘’“”•–—˜™š›œ\u{FFFD}žŸ\
         \u{A0}¡¢£¤¥¦§¨©ª«¬\u{AD}®¯\
         °±²³´µ¶·¸¹º»¼½¾¿\
         ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏ\
         ÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞß\
         àáâãäåæçèéêëìíîï\
         ðñòóôõö÷øùúûüýþÿ"),
    (&["WINDOWS-1253", "CP1253"],
        "€\u{FFFD}‚ƒ„…†‡\u{FFFD}‰\u{FFFD}‹\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}‘’“”•–—\u{FFFD}™\u{FFFD}›\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{A0}΅Ά£¤¥¦§¨©\u{FFFD}«¬\u{AD}®―\
         °±²³΄µ¶·ΈΉΊ»Ό½ΎΏ\
         ΐΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟ\
         ΠΡ\u{FFFD}ΣΤΥΦΧΨΩΪΫάέήί\
         ΰαβγδεζηθικλμνξο\
         πρςστυφχψωϊϋόύώ\u{FFFD}"),
    (&["WINDOWS-1254", "CP1254"],
        "€\u{FFFD}‚ƒ„…†‡ˆ‰Š‹Œ\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}‘’“”•–—˜™š›œ\u{FFFD}\u{FFFD}Ÿ\
         \u{A0}¡¢£¤¥¦§¨©ª«¬\u{AD}®¯\
         °±²³´µ¶·¸¹º»¼½¾¿\
         ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏ\
         ĞÑÒÓÔÕÖ×ØÙÚÛÜİŞß\
         àáâãäåæçèéêëìíîï\
         ğñòóôõö÷øùúûüışÿ"),
    (&["WINDOWS-1255", "CP1255"],
        "€\u{FFFD}‚ƒ„…†‡ˆ‰\u{FFFD}‹\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}‘’“”•–—˜™\u{FFFD}›\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{A0}¡¢£₪¥¦§¨©×«¬\u{AD}®¯\
         °±²³´µ¶·¸¹÷»¼½¾¿\
         \u{5B0}\u{5B1}\u{5B2}\u{5B3}\u{5B4}\u{5B5}\u{5B6}\u{5B7}\u{5B8}\u{5B9}\u{FFFD}\u{5BB}\u{5BC}\u{5BD}\u{5BE}\u{5BF}\
         \u{5C0}\u{5C1}\u{5C2}\u{5C3}\u{5F0}\u{5F1}\u{5F2}\u{5F3}\u{5F4}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{5D0}\u{5D1}\u{5D2}\u{5D3}\u{5D4}\u{5D5}\u{5D6}\u{5D7}\u{5D8}\u{5D9}\u{5DA}\u{5DB}\u{5DC}\u{5DD}\u{5DE}\u{5DF}\
         \u{5E0}\u{5E1}\u{5E2}\u{5E3}\u{5E4}\u{5E5}\u{5E6}\u{5E7}\u{5E8}\u{5E9}\u{5EA}\u{FFFD}\u{FFFD}\u{200E}\u{200F}\u{FFFD}"),
    (&["WINDOWS-1256", "CP1256"],
        "€\u{67E}‚ƒ„…†‡ˆ‰\u{679}‹Œ\u{686}\u{698}\u{688}\
         \u{6AF}‘’“”•–—\u{6A9}™\u{691}›œ\u{200C}\u{200D}\u{6BA}\
         \u{A0}،¢£¤¥¦§¨©\u{6BE}«¬\u{AD}®¯\
         °±²³´µ¶·¸¹\u{61B}»¼½¾\u{61F}\
         \u{6C1}\u{621}\u{622}\u{623}\u{624}\u{625}\u{626}\u{627}\u{628}\u{629}\u{62A}\u{62B}\u{62C}\u{62D}\u{62E}\u{62F}\
         \u{630}\u{631}\u{632}\u{633}\u{634}\u{635}\u{636}×\u{637}\u{638}\u{639}\u{63A}\u{640}\u{641}\u{642}\u{643}\
         à\u{644}â\u{645}\u{646}\u{647}\u{648}çèéêë\u{649}\u{64A}îï\
         \u{64B}\u{64C}\u{64D}\u{64E}ô\u{64F}\u{650}÷\u{651}ù\u{652}ûü\u{200E}\u{200F}\u{6D2}"),
    (&["WINDOWS-1257", "CP1257"],
        "€\u{FFFD}‚\u{FFFD}„…†‡\u{FFFD}‰\u{FFFD}‹\u{FFFD}¨ˇ¸\
         \u{FFFD}‘’“”•–—\u{FFFD}™\u{FFFD}›\u{FFFD}¯˛\u{FFFD}\
         \u{A0}\u{FFFD}¢£¤\u{FFFD}¦§Ø©Ŗ«¬\u{AD}®Æ\
         °±²³´µ¶·ø¹ŗ»¼½¾æ\
         ĄĮĀĆÄÅĘĒČÉŹĖĢĶĪĻ\
         ŠŃŅÓŌÕÖ×ŲŁŚŪÜŻŽß\
         ąįāćäåęēčéźėģķīļ\
         šńņóōõö÷ųłśūüżž˙"),
    (&["WINDOWS-1258", "CP1258"],
        "€\u{FFFD}‚ƒ„…†‡ˆ‰\u{FFFD}‹Œ\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}‘’“”•–—˜™\u{FFFD}›œ\u{FFFD}\u{FFFD}Ÿ\
         \u{A0}¡¢£¤¥¦§¨©ª«¬\u{AD}®¯\
         °±²³´µ¶·¸¹º»¼½¾¿\
         ÀÁÂĂÄÅÆÇÈÉÊË\u{300}ÍÎÏ\
         ĐÑ\u{309}ÓÔƠÖ×ØÙÚÛÜƯ\u{303}ß\
         àáâăäåæçèéêë\u{301}íîï\
         đñ\u{323}óôơö÷øùúûüư₫ÿ"),
    (&["WINDOWS-874", "CP874"],
        "€\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}…\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{FFFD}‘’“”•–—\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\
         \u{A0}กขฃคฅฆงจฉชซฌญฎฏ\
         ฐฑฒณดตถทธนบปผฝพฟ\
         ภมยรฤลฦวศษสหฬอฮฯ\
         ะ\u{E31}าำ\u{E34}\u{E35}\u{E36}\u{E37}\u{E38}\u{E39}\u{E3A}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}฿\
         เแโใไๅๆ\u{E47}\u{E48}\u{E49}\u{E4A}\u{E4B}\u{E4C}\u{E4D}\u{E4E}๏\
         ๐๑๒๓๔๕๖๗๘๙๚๛\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
    (&["KOI8-R"],
        "─│┌┐└┘├┤┬┴┼▀▄█▌▐\
         ░▒▓⌠■∙√≈≤≥\u{A0}⌡°²·÷\
         ═║╒ё╓╔╕╖╗╘╙╚╛╜╝╞\
         ╟╠╡Ё╢╣╤╥╦╧╨╩╪╫╬©\
         юабцдефгхийклмно\
         пярстужвьызшэщчъ\
         ЮАБЦДЕФГХИЙКЛМНО\
         ПЯРСТУЖВЬЫЗШЭЩЧЪ"),
    (&["KOI8-U"],
        "─│┌┐└┘├┤┬┴┼▀▄█▌▐\
         ░▒▓⌠■∙√≈≤≥\u{A0}⌡°²·÷\
         ═║╒ёє╔ії╗╘╙╚╛ґ╝╞\
         ╟╠╡ЁЄ╣ІЇ╦╧╨╩╪Ґ╬©\
         юабцдефгхийклмно\
         пярстужвьызшэщчъ\
         ЮАБЦДЕФГХИЙКЛМНО\
         ПЯРСТУЖВЬЫЗШЭЩЧЪ"),
    (&["IBM437", "CP437"],
        "ÇüéâäàåçêëèïîìÄÅ\
         ÉæÆôöòûùÿÖÜ¢£¥₧ƒ\
         áíóúñÑªº¿⌐¬½¼¡«»\
         ░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
         └┴┬├─┼╞╟╚╔╩╦╠═╬╧\
         ╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀\
         αßΓπΣσµτΦΘΩδ∞φε∩\
         ≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}"),
    (&["IBM850", "CP850"],
        "ÇüéâäàåçêëèïîìÄÅ\
         ÉæÆôöòûùÿÖÜø£Ø×ƒ\
         áíóúñÑªº¿®¬½¼¡«»\
         ░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐\
         └┴┬├─┼ãÃ╚╔╩╦╠═╬¤\
         ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀\
         ÓßÔÒõÕµþÞÚÛÙýÝ¯´\
         \u{AD}±‗¾¶§÷¸°¨·¹³²■\u{A0}"),
    (&["IBM852", "CP852"],
        "ÇüéâäůćçłëŐőîŹÄĆ\
         ÉĹĺôöĽľŚśÖÜŤťŁ×č\
         áíóúĄąŽžĘę¬źČş«»\
         ░▒▓│┤ÁÂĚŞ╣║╗╝Żż┐\
         └┴┬├─┼Ăă╚╔╩╦╠═╬¤\
         đĐĎËďŇÍÎě┘┌█▄ŢŮ▀\
         ÓßÔŃńňŠšŔÚŕŰýÝţ´\
         \u{AD}˝˛ˇ˘§÷¸°¨˙űŘř■\u{A0}"),
    (&["IBM866", "CP866"],
        "АБВГДЕЖЗИЙКЛМНОП\
         РСТУФХЦЧШЩЪЫЬЭЮЯ\
         абвгдежзийклмноп\
         ░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
         └┴┬├─┼╞╟╚╔╩╦╠═╬╧\
         ╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀\
         рстуфхцчшщъыьэюя\
         ЁёЄєЇїЎў°∙·√№¤■\u{A0}"),
];

/// Whether every byte is a character of its own in an encoding that
/// [`decode_legacy`] knows.
pub fn is_single_byte(encoding: &str) -> bool {
    let name = encoding.to_ascii_uppercase().replace('_', "-");
    matches!(name.as_str(), "ISO-8859-1" | "LATIN1" | "ISO-LATIN-1" | "L1" | "US-ASCII" | "ASCII")
        || TABLES.iter().any(|(names, _)| names.contains(&name.as_str()))
}

/// Decodes bytes in an encoding other than those of Unicode, or gives the offset
/// of bytes that have no character. `None` if the encoding is not known.
pub fn decode_legacy(encoding: &str, bytes: &[u8]) -> Option<Result<String, usize>> {
    let name = encoding.to_ascii_uppercase().replace('_', "-");
    let table = match name.as_str() {
        "ISO-8859-1" | "LATIN1" | "ISO-LATIN-1" | "L1" => "",
        "US-ASCII" | "ASCII" => {
            let wrong = bytes.iter().position(|b| !b.is_ascii());
            return Some(wrong.map_or_else(|| Ok(bytes.iter().map(|b| char::from(*b)).collect()), Err));
        }
        other => match TABLES.iter().find(|(names, _)| names.contains(&other)) {
            Some((_, table)) => table,
            None => return multibyte::decode(other, bytes),
        },
    };
    let table: Vec<char> = table.chars().collect();
    let first = 256 - table.len();
    let decoded = bytes.iter().enumerate().map(|(offset, byte)| {
        let index = usize::from(*byte).checked_sub(first);
        let c = index.map_or(char::from(*byte), |i| table.get(i).copied().unwrap_or(char::REPLACEMENT_CHARACTER));
        if c == char::REPLACEMENT_CHARACTER { Err(offset) } else { Ok(c) }
    });
    Some(decoded.collect())
}

/// How many of these bytes, the first ones of a longer text in such an encoding,
/// can be decoded without those that follow. The rest starts like a
/// text of its own.
pub fn complete_length(encoding: &str, bytes: &[u8]) -> usize {
    let name = encoding.to_ascii_uppercase().replace('_', "-");
    if is_single_byte(&name) { bytes.len() } else { multibyte::complete_length(&name, bytes) }
}

/// Decodes UTF-32 without a byte order mark, or gives the offset of an error.
pub fn decode_utf32(bytes: &[u8], big_endian: bool) -> Result<String, usize> {
    let units = bytes.chunks(4).enumerate().map(|(i, unit)| {
        let unit: [u8; 4] = unit.try_into().map_err(|_| i * 4)?;
        let value = if big_endian { u32::from_be_bytes(unit) } else { u32::from_le_bytes(unit) };
        char::from_u32(value).ok_or(i * 4)
    });
    units.collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn tables() {
        let mut seen = std::collections::HashSet::new();
        for (names, table) in TABLES {
            let count = table.chars().count();
            assert!(count <= 128 && count % 16 == 0, "{names:?}: {count}");
            assert!(names.iter().all(|n| seen.insert(*n)), "{names:?}");
            let mut characters: Vec<char> = table.chars().filter(|c| *c != '\u{FFFD}').collect();
            let all = characters.len();
            characters.sort_unstable();
            characters.dedup();
            assert_eq!(characters.len(), all, "{names:?}");
        }
    }

    #[test]
    fn decoding() {
        let decode = |name: &str, bytes: &[u8]| decode_legacy(name, bytes).unwrap();
        for (name, bytes, text) in [
            ("windows-1252", &b"a\x80\x9F\xE4"[..], "a\u{20AC}\u{178}\u{E4}"),
            ("cp1251", b"\xCF\xF0\xE8", "\u{41F}\u{440}\u{438}"),
            ("ISO_8859-2", b"\xB1\x85", "\u{105}\u{85}"),
            ("iso-8859-15", b"\xA4\xA5", "\u{20AC}\u{A5}"),
            ("iso-8859-7", b"\xE1", "\u{3B1}"),
            ("ISO-8859-8-I", b"\xE0\xFA", "\u{5D0}\u{5EA}"),
            ("koi8-r", b"\xF0\xD2", "\u{41F}\u{440}"),
            ("koi8-u", b"\xA4", "\u{454}"),
            ("TIS-620", b"\xA1", "\u{E01}"),
            ("ibm866", b"\x8F", "\u{41F}"),
            ("ibm437", b"\xE1\xFF", "\u{DF}\u{A0}"),
            ("latin1", b"\x80\xFF", "\u{80}\u{FF}"),
        ] {
            assert_eq!(decode(name, bytes).as_deref(), Ok(text), "{name}");
        }
        assert_eq!(decode("windows-1252", b"ab\x81"), Err(2));
        assert_eq!(decode("ascii", b"a\x80"), Err(1));
        assert_eq!(decode("Shift_JIS", b"\x93\xFA").as_deref(), Ok("日"));
        assert!(decode_legacy("EBCDIC-US", b"").is_none());
        assert_eq!(decode_utf32(b"\0\0\0a\0\x01\xF6\0", true).as_deref(), Ok("a\u{1F600}"));
        assert_eq!(decode_utf32(b"a\0\0\0", false).as_deref(), Ok("a"));
        assert_eq!(decode_utf32(b"\0\0\xD8\0", true), Err(0));
        assert_eq!(decode_utf32(b"\0\0\0a\0", true), Err(4));
    }
}
