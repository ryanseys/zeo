# `succ` carries within the kind of the rightmost letter or digit, whatever
# encoding the string is in, and `upto` counts with it.
["az", "zz", "Zz9", "a-9", "-9", "", "é", "az-", "1.9.9", "<<koala>>", "***", "あん", "\xff", "a\xff"].each do |s|
  %w[UTF-8 UTF-16LE EUC-JP Shift_JIS ISO-8859-1 GB18030 BINARY].each do |enc|
    t = s.valid_encoding? && enc != "BINARY" ? (s.encode(enc) rescue next) : s.dup.force_encoding(enc)
    n = t.succ
    puts "#{s.dump} #{enc} #{n.dump} #{n.encoding}"
  end
end
p "a".upto("e").to_a, "9".upto("11").to_a, "25".upto("5").to_a, "07".upto("11").to_a
p "a".upto("e", true).to_a, "aa".upto("b").to_a, "あ".upto("お").to_a
p "99999999999999999998".upto("100000000000000000001").to_a
p :az.succ, :"é".encode("ISO-8859-1").succ rescue p $!.class
__END__
"az" UTF-8 "ba" UTF-8
"az" UTF-16LE "b\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"az" EUC-JP "ba" EUC-JP
"az" Shift_JIS "ba" Shift_JIS
"az" ISO-8859-1 "ba" ISO-8859-1
"az" GB18030 "ba" GB18030
"az" BINARY "ba" ASCII-8BIT
"zz" UTF-8 "aaa" UTF-8
"zz" UTF-16LE "a\x00a\x00a\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"zz" EUC-JP "aaa" EUC-JP
"zz" Shift_JIS "aaa" Shift_JIS
"zz" ISO-8859-1 "aaa" ISO-8859-1
"zz" GB18030 "aaa" GB18030
"zz" BINARY "aaa" ASCII-8BIT
"Zz9" UTF-8 "AAa0" UTF-8
"Zz9" UTF-16LE "A\x00A\x00a\x000\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"Zz9" EUC-JP "AAa0" EUC-JP
"Zz9" Shift_JIS "AAa0" Shift_JIS
"Zz9" ISO-8859-1 "AAa0" ISO-8859-1
"Zz9" GB18030 "AAa0" GB18030
"Zz9" BINARY "AAa0" ASCII-8BIT
"a-9" UTF-8 "a-10" UTF-8
"a-9" UTF-16LE "a\x00-\x001\x000\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"a-9" EUC-JP "a-10" EUC-JP
"a-9" Shift_JIS "a-10" Shift_JIS
"a-9" ISO-8859-1 "a-10" ISO-8859-1
"a-9" GB18030 "a-10" GB18030
"a-9" BINARY "a-10" ASCII-8BIT
"-9" UTF-8 "-10" UTF-8
"-9" UTF-16LE "-\x001\x000\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"-9" EUC-JP "-10" EUC-JP
"-9" Shift_JIS "-10" Shift_JIS
"-9" ISO-8859-1 "-10" ISO-8859-1
"-9" GB18030 "-10" GB18030
"-9" BINARY "-10" ASCII-8BIT
"" UTF-8 "" UTF-8
"" UTF-16LE "".dup.force_encoding("UTF-16LE") UTF-16LE
"" EUC-JP "" EUC-JP
"" Shift_JIS "" Shift_JIS
"" ISO-8859-1 "" ISO-8859-1
"" GB18030 "" GB18030
"" BINARY "" ASCII-8BIT
"\u00E9" UTF-8 "\u00EA" UTF-8
"\u00E9" UTF-16LE "\xEA\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\u00E9" EUC-JP "\x8F\xAB\xB2" EUC-JP
"\u00E9" ISO-8859-1 "\xEA" ISO-8859-1
"\u00E9" GB18030 "\xA8\xA7" GB18030
"\u00E9" BINARY "\xC3\xAA" ASCII-8BIT
"az-" UTF-8 "ba-" UTF-8
"az-" UTF-16LE "b\x00a\x00-\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"az-" EUC-JP "ba-" EUC-JP
"az-" Shift_JIS "ba-" Shift_JIS
"az-" ISO-8859-1 "ba-" ISO-8859-1
"az-" GB18030 "ba-" GB18030
"az-" BINARY "ba-" ASCII-8BIT
"1.9.9" UTF-8 "2.0.0" UTF-8
"1.9.9" UTF-16LE "2\x00.\x000\x00.\x000\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"1.9.9" EUC-JP "2.0.0" EUC-JP
"1.9.9" Shift_JIS "2.0.0" Shift_JIS
"1.9.9" ISO-8859-1 "2.0.0" ISO-8859-1
"1.9.9" GB18030 "2.0.0" GB18030
"1.9.9" BINARY "2.0.0" ASCII-8BIT
"<<koala>>" UTF-8 "<<koalb>>" UTF-8
"<<koala>>" UTF-16LE "<\x00<\x00k\x00o\x00a\x00l\x00b\x00>\x00>\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"<<koala>>" EUC-JP "<<koalb>>" EUC-JP
"<<koala>>" Shift_JIS "<<koalb>>" Shift_JIS
"<<koala>>" ISO-8859-1 "<<koalb>>" ISO-8859-1
"<<koala>>" GB18030 "<<koalb>>" GB18030
"<<koala>>" BINARY "<<koalb>>" ASCII-8BIT
"***" UTF-8 "**+" UTF-8
"***" UTF-16LE "*\x00*\x00+\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"***" EUC-JP "**+" EUC-JP
"***" Shift_JIS "**+" Shift_JIS
"***" ISO-8859-1 "**+" ISO-8859-1
"***" GB18030 "**+" GB18030
"***" BINARY "**+" ASCII-8BIT
"\u3042\u3093" UTF-8 "\u3042\u3094" UTF-8
"\u3042\u3093" UTF-16LE "B0\x940".dup.force_encoding("UTF-16LE") UTF-16LE
"\u3042\u3093" EUC-JP "\xA4\xA2\xA4\xF4" EUC-JP
"\u3042\u3093" Shift_JIS "\x82\xA0\x82\xF2" Shift_JIS
"\u3042\u3093" GB18030 "\xA4\xA2\xA4\xF4" GB18030
"\u3042\u3093" BINARY "\xE3\x81\x82\xE3\x82\x94" ASCII-8BIT
"\xFF" UTF-8 "\x01\xFF" UTF-8
"\xFF" UTF-16LE "\x01\xFF".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFF" EUC-JP "\x01\xFF" EUC-JP
"\xFF" Shift_JIS "\x01\xFF" Shift_JIS
"\xFF" ISO-8859-1 "\xF8\xF8" ISO-8859-1
"\xFF" GB18030 "\x01\xFF" GB18030
"\xFF" BINARY "\x01\x00" ASCII-8BIT
"a\xFF" UTF-8 "b\xFF" UTF-8
"a\xFF" UTF-16LE "b\xFF".dup.force_encoding("UTF-16LE") UTF-16LE
"a\xFF" EUC-JP "b\xFF" EUC-JP
"a\xFF" Shift_JIS "b\xFF" Shift_JIS
"a\xFF" ISO-8859-1 "b\xF8" ISO-8859-1
"a\xFF" GB18030 "b\xFF" GB18030
"a\xFF" BINARY "b\xFF" ASCII-8BIT
["a", "b", "c", "d", "e"]
["9", "10", "11"]
[]
["07", "08", "09", "10", "11"]
["a", "b", "c", "d"]
["aa"]
["あ", "ぃ", "い", "ぅ", "う", "ぇ", "え", "ぉ", "お"]
["99999999999999999998", "99999999999999999999", "100000000000000000000", "100000000000000000001"]
NoMethodError
