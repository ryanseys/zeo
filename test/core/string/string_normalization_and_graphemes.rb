# Normalization and grapheme clusters are for the encodings that hold
# Unicode's characters.
def show
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

["é", "e\u0301", "ﬁ", "각"].each do |s|
  %w[UTF-8 UTF-16BE UTF-32LE GB18030 EUC-JP].each do |enc|
    t = s.encode(enc) rescue next
    %i[nfc nfd nfkc nfkd].each { |f| show { [t.unicode_normalize(f), t.unicode_normalized?(f)] } }
  end
end
show { "a".b.unicode_normalize }
show { "a".encode("US-ASCII").unicode_normalize(:any) }
show { "a".unicode_normalize(:any) }
show { "a".unicode_normalize("nfc") }
show { "\xff".unicode_normalize }
s = +"e\u0301"
p s.unicode_normalize!.equal?(s), s.length

["e\u0301x", "a\r\nb", "🏳️‍🌈🇨🇦🇫🇷", "e\u0301\xcc\xffa"].each do |s|
  show { s.grapheme_clusters }
end
show { "e\u0301🏳️‍🌈".encode("UTF-16LE").grapheme_clusters }
show { "あい".encode("EUC-JP").grapheme_clusters }
show { "ab".dup.force_encoding("UTF-7").grapheme_clusters }
show { "e\u0301x".grapheme_clusters { |g| p g } }
__END__
["é", true]
["é", false]
["é", true]
["é", false]
["\u00E9", true]
["e\u0301", false]
["\u00E9", true]
["e\u0301", false]
["\u00E9", true]
["e\u0301", false]
["\u00E9", true]
["e\u0301", false]
["\x{A8A6}", true]
["e\x{8130BC37}", false]
["\x{A8A6}", true]
["e\x{8130BC37}", false]
Encoding::CompatibilityError: Unicode Normalization not appropriate for EUC-JP
Encoding::CompatibilityError: Unicode Normalization not appropriate for EUC-JP
Encoding::CompatibilityError: Unicode Normalization not appropriate for EUC-JP
Encoding::CompatibilityError: Unicode Normalization not appropriate for EUC-JP
["é", false]
["é", true]
["é", false]
["é", true]
["\u00E9", false]
["e\u0301", true]
["\u00E9", false]
["e\u0301", true]
["\u00E9", false]
["e\u0301", true]
["\u00E9", false]
["e\u0301", true]
["\x{A8A6}", false]
["e\x{8130BC37}", true]
["\x{A8A6}", false]
["e\x{8130BC37}", true]
["ﬁ", true]
["ﬁ", true]
["fi", false]
["fi", false]
["\uFB01", true]
["\uFB01", true]
["fi", false]
["fi", false]
["\uFB01", true]
["\uFB01", true]
["fi", false]
["fi", false]
["\x{8430B233}", true]
["\x{8430B233}", true]
["fi", false]
["fi", false]
["각", true]
["각", false]
["각", true]
["각", false]
["\uAC01", true]
["\u1100\u1161\u11A8", false]
["\uAC01", true]
["\u1100\u1161\u11A8", false]
["\uAC01", true]
["\u1100\u1161\u11A8", false]
["\uAC01", true]
["\u1100\u1161\u11A8", false]
["\x{8237CF36}", true]
["\x{81339D36}\x{8133A733}\x{8133AE34}", false]
["\x{8237CF36}", true]
["\x{81339D36}\x{8133A733}\x{8133AE34}", false]
Encoding::CompatibilityError: Unicode Normalization not appropriate for ASCII-8BIT
"a"
ArgumentError: Invalid normalization form any.
ArgumentError: Invalid normalization form nfc.
ArgumentError: invalid byte sequence in UTF-8
true
1
["é", "x"]
["a", "\r\n", "b"]
["🏳️‍🌈", "🇨🇦", "🇫🇷"]
["é", "\xCC", "\xFF", "a"]
["e\u0301", "\u{1F3F3}\uFE0F\u200D\u{1F308}"]
["\x{A4A2}", "\x{A4A4}"]
["\x61", "\x62"]
"é"
"x"
"éx"
