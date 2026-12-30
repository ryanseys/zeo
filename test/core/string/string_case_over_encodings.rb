# Case mapping is Unicode's own where the encoding is, what the encoding can
# show of it in the single-byte ones, and ASCII's in the rest.
def show
  r = yield
  puts r.is_a?(String) ? "#{r.dump} #{r.encoding}" : r.inspect
rescue => e
  puts "#{e.class}: #{e.message}"
end

%w[UTF-8 UTF-16LE UTF-32BE ISO-8859-1 ISO-8859-3 ISO-8859-9 Windows-1257 EUC-JP KOI8-R].each do |enc|
  ["iIß é", "Éa", "ıİ", "ǆǅ", "µ", "ΟΣ ς"].each do |s|
    t = s.encode(enc) rescue next
    show { t.upcase }
    show { t.downcase }
    show { t.swapcase }
    show { t.capitalize }
    show { t.swapcase(:turkic) }
    show { t.capitalize(:ascii) }
    show { t.downcase(:fold) }
  end
end
show { "a\xff".upcase }
show { "a\xff".upcase(:ascii) }
show { "a\xff".swapcase(:ascii) }
show { "a\xff".force_encoding("US-ASCII").upcase }
show { "a\xff".force_encoding("EUC-JP").upcase }
show { "a".dup.force_encoding("UTF-7").upcase }
show { "É".casecmp?("é".encode("ISO-8859-1")) }
show { "É".encode("ISO-8859-1").casecmp?("é".encode("ISO-8859-1")) }
show { "ΟΔΟΣ".downcase }
show { "Აბ".capitalize }
__END__
"IISS \u00C9" UTF-8
"ii\u00DF \u00E9" UTF-8
"IiSS \u00C9" UTF-8
"Ii\u00DF \u00E9" UTF-8
"\u0130\u0131SS \u00C9" UTF-8
"Ii\u00DF \u00E9" UTF-8
"iiss \u00E9" UTF-8
"\u00C9A" UTF-8
"\u00E9a" UTF-8
"\u00E9A" UTF-8
"\u00C9a" UTF-8
"\u00E9A" UTF-8
"\u00C9a" UTF-8
"\u00E9a" UTF-8
"I\u0130" UTF-8
"\u0131i\u0307" UTF-8
"Ii\u0307" UTF-8
"Ii\u0307" UTF-8
"Ii" UTF-8
"\u0131\u0130" UTF-8
"\u0131i\u0307" UTF-8
"\u01C4\u01C4" UTF-8
"\u01C6\u01C6" UTF-8
"\u01C4d\u017D" UTF-8
"\u01C5\u01C6" UTF-8
"\u01C4d\u017D" UTF-8
"\u01C6\u01C5" UTF-8
"\u01C6\u01C6" UTF-8
"\u039C" UTF-8
"\u00B5" UTF-8
"\u039C" UTF-8
"\u039C" UTF-8
"\u039C" UTF-8
"\u00B5" UTF-8
"\u03BC" UTF-8
"\u039F\u03A3 \u03A3" UTF-8
"\u03BF\u03C3 \u03C2" UTF-8
"\u03BF\u03C3 \u03A3" UTF-8
"\u039F\u03C3 \u03C2" UTF-8
"\u03BF\u03C3 \u03A3" UTF-8
"\u039F\u03A3 \u03C2" UTF-8
"\u03BF\u03C3 \u03C3" UTF-8
"I\x00I\x00S\x00S\x00 \x00\xC9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"i\x00i\x00\xDF\x00 \x00\xE9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00S\x00S\x00 \x00\xC9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00\xDF\x00 \x00\xE9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"0\x011\x01S\x00S\x00 \x00\xC9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00\xDF\x00 \x00\xE9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"i\x00i\x00s\x00s\x00 \x00\xE9\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC9\x00A\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE9\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE9\x00A\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC9\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE9\x00A\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC9\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE9\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x000\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"1\x01i\x00\a\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00\a\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00\a\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"I\x00i\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"1\x010\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"1\x01i\x00\a\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC4\x01\xC4\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC6\x01\xC6\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC4\x01d\x00}\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC5\x01\xC6\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC4\x01d\x00}\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC6\x01\xC5\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\xC6\x01\xC6\x01".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9C\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xB5\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9C\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9C\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9C\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xB5\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xBC\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9F\x03\xA3\x03 \x00\xA3\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xBF\x03\xC3\x03 \x00\xC2\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xBF\x03\xC3\x03 \x00\xA3\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9F\x03\xC3\x03 \x00\xC2\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xBF\x03\xC3\x03 \x00\xA3\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x9F\x03\xA3\x03 \x00\xC2\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\xBF\x03\xC3\x03 \x00\xC3\x03".dup.force_encoding("UTF-16LE") UTF-16LE
"\x00\x00\x00I\x00\x00\x00I\x00\x00\x00S\x00\x00\x00S\x00\x00\x00 \x00\x00\x00\xC9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00i\x00\x00\x00i\x00\x00\x00\xDF\x00\x00\x00 \x00\x00\x00\xE9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i\x00\x00\x00S\x00\x00\x00S\x00\x00\x00 \x00\x00\x00\xC9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i\x00\x00\x00\xDF\x00\x00\x00 \x00\x00\x00\xE9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x010\x00\x00\x011\x00\x00\x00S\x00\x00\x00S\x00\x00\x00 \x00\x00\x00\xC9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i\x00\x00\x00\xDF\x00\x00\x00 \x00\x00\x00\xE9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00i\x00\x00\x00i\x00\x00\x00s\x00\x00\x00s\x00\x00\x00 \x00\x00\x00\xE9".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xC9\x00\x00\x00A".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xE9\x00\x00\x00a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xE9\x00\x00\x00A".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xC9\x00\x00\x00a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xE9\x00\x00\x00A".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xC9\x00\x00\x00a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xE9\x00\x00\x00a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x010".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x011\x00\x00\x00i\x00\x00\x03\a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i\x00\x00\x03\a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i\x00\x00\x03\a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00I\x00\x00\x00i".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x011\x00\x00\x010".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x011\x00\x00\x00i\x00\x00\x03\a".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC4\x00\x00\x01\xC4".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC6\x00\x00\x01\xC6".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC4\x00\x00\x00d\x00\x00\x01}".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC5\x00\x00\x01\xC6".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC4\x00\x00\x00d\x00\x00\x01}".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC6\x00\x00\x01\xC5".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x01\xC6\x00\x00\x01\xC6".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9C".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xB5".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9C".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9C".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9C".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x00\xB5".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\xBC".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9F\x00\x00\x03\xA3\x00\x00\x00 \x00\x00\x03\xA3".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\xBF\x00\x00\x03\xC3\x00\x00\x00 \x00\x00\x03\xC2".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\xBF\x00\x00\x03\xC3\x00\x00\x00 \x00\x00\x03\xA3".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9F\x00\x00\x03\xC3\x00\x00\x00 \x00\x00\x03\xC2".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\xBF\x00\x00\x03\xC3\x00\x00\x00 \x00\x00\x03\xA3".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\x9F\x00\x00\x03\xA3\x00\x00\x00 \x00\x00\x03\xC2".dup.force_encoding("UTF-32BE") UTF-32BE
"\x00\x00\x03\xBF\x00\x00\x03\xC3\x00\x00\x00 \x00\x00\x03\xC3".dup.force_encoding("UTF-32BE") UTF-32BE
"IISS \xC9" ISO-8859-1
"ii\xDF \xE9" ISO-8859-1
"IiSS \xC9" ISO-8859-1
"Ii\xDF \xE9" ISO-8859-1
"IiSS \xC9" ISO-8859-1
"Ii\xDF \xE9" ISO-8859-1
"iiss \xE9" ISO-8859-1
"\xC9A" ISO-8859-1
"\xE9a" ISO-8859-1
"\xE9A" ISO-8859-1
"\xC9a" ISO-8859-1
"\xE9A" ISO-8859-1
"\xC9a" ISO-8859-1
"\xE9a" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"\xB5" ISO-8859-1
"IISS \xC9" ISO-8859-3
"ii\xDF \xE9" ISO-8859-3
"IiSS \xC9" ISO-8859-3
"Ii\xDF \xE9" ISO-8859-3
"\xA9\xB9SS \xC9" ISO-8859-3
"Ii\xDF \xE9" ISO-8859-3
"iiss \xE9" ISO-8859-3
"\xC9A" ISO-8859-3
"\xE9a" ISO-8859-3
"\xE9A" ISO-8859-3
"\xC9a" ISO-8859-3
"\xE9A" ISO-8859-3
"\xC9a" ISO-8859-3
"\xE9a" ISO-8859-3
"I\xA9" ISO-8859-3
"\xB9i" ISO-8859-3
"Ii" ISO-8859-3
"Ii" ISO-8859-3
"Ii" ISO-8859-3
"\xB9\xA9" ISO-8859-3
"\xB9i" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"\xB5" ISO-8859-3
"IISS \xC9" ISO-8859-9
"ii\xDF \xE9" ISO-8859-9
"IiSS \xC9" ISO-8859-9
"Ii\xDF \xE9" ISO-8859-9
"\xDD\xFDSS \xC9" ISO-8859-9
"Ii\xDF \xE9" ISO-8859-9
"iiss \xE9" ISO-8859-9
"\xC9A" ISO-8859-9
"\xE9a" ISO-8859-9
"\xE9A" ISO-8859-9
"\xC9a" ISO-8859-9
"\xE9A" ISO-8859-9
"\xC9a" ISO-8859-9
"\xE9a" ISO-8859-9
"I\xDD" ISO-8859-9
"\xFDi" ISO-8859-9
"Ii" ISO-8859-9
"Ii" ISO-8859-9
"Ii" ISO-8859-9
"\xFD\xDD" ISO-8859-9
"\xFDi" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"\xB5" ISO-8859-9
"IISS \xC9" Windows-1257
"ii\xDF \xE9" Windows-1257
"IiSS \xC9" Windows-1257
"Ii\xDF \xE9" Windows-1257
"\xA9\xB9SS \xC9" Windows-1257
"Ii\xDF \xE9" Windows-1257
"iiss \xE9" Windows-1257
"\xC9A" Windows-1257
"\xE9a" Windows-1257
"\xE9A" Windows-1257
"\xC9a" Windows-1257
"\xE9A" Windows-1257
"\xC9a" Windows-1257
"\xE9a" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"\xB5" Windows-1257
"II\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"Ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"Ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"Ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"Ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"ii\x8F\xA9\xCE \x8F\xAB\xB1" EUC-JP
"\x8F\xAA\xB1A" EUC-JP
"\x8F\xAA\xB1a" EUC-JP
"\x8F\xAA\xB1A" EUC-JP
"\x8F\xAA\xB1a" EUC-JP
"\x8F\xAA\xB1A" EUC-JP
"\x8F\xAA\xB1a" EUC-JP
"\x8F\xAA\xB1a" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\x8F\xA9\xC5\x8F\xAA\xC4" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
"\xA6\xAF\xA6\xB2 \x8F\xA6\xF8" EUC-JP
ArgumentError: input string invalid
"A\xFF" UTF-8
ArgumentError: input string invalid
"A\xFF" US-ASCII
ArgumentError: input string invalid
Encoding::CompatibilityError: incompatible encoding with this operation: UTF-7
nil
true
"\u03BF\u03B4\u03BF\u03C3" UTF-8
"\u10D0\u10D1" UTF-8
