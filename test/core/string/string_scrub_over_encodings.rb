# `scrub` replaces what is no character, in the string's own encoding.
def show
  r = yield
  puts r.is_a?(String) ? "#{r.dump} #{r.encoding}" : r.inspect
rescue => e
  puts "#{e.class}: #{e.message}"
end

["a\xffb", "\xe3\x81", "\xf0\x9f\x98x", "ok", "\xe3\x81\xff\xe3\x81\x82"].each do |s|
  %w[UTF-8 US-ASCII EUC-JP Shift_JIS UTF-16BE UTF-16LE UTF-32LE GB18030 BINARY].each do |enc|
    show { s.dup.force_encoding(enc).scrub }
    show { s.dup.force_encoding(enc).scrub { |b| "<#{b.bytes.size}>".encode(enc) } }
  end
end
show { "a\xff".scrub("") }
show { "a\xff".scrub("é") }
show { "a\xff".scrub("\xfe") }
show { "a\xff".scrub("é".encode("EUC-JP")) }
show { "a\xff".scrub(1) }
__END__
"a\uFFFDb" UTF-8
"a<1>b" UTF-8
"a?b" US-ASCII
"a<1>b" US-ASCII
"a?b" EUC-JP
"a<1>b" EUC-JP
"a?b" Shift_JIS
"a<1>b" Shift_JIS
"a\xFF\xFF\xFD".dup.force_encoding("UTF-16BE") UTF-16BE
"a\xFF\x00<\x001\x00>".dup.force_encoding("UTF-16BE") UTF-16BE
"a\xFF\xFD\xFF".dup.force_encoding("UTF-16LE") UTF-16LE
"a\xFF<\x001\x00>\x00".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFD\xFF\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"<\x00\x00\x003\x00\x00\x00>\x00\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"a?b" GB18030
"a<1>b" GB18030
"a\xFFb" ASCII-8BIT
"a\xFFb" ASCII-8BIT
"\uFFFD" UTF-8
"<2>" UTF-8
"??" US-ASCII
"<1><1>" US-ASCII
"??" EUC-JP
"<1><1>" EUC-JP
"\xE3\x81" Shift_JIS
"\xE3\x81" Shift_JIS
"\xE3\x81".dup.force_encoding("UTF-16BE") UTF-16BE
"\xE3\x81".dup.force_encoding("UTF-16BE") UTF-16BE
"\xE3\x81".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE3\x81".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFD\xFF\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"<\x00\x00\x002\x00\x00\x00>\x00\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"\xE3\x81" GB18030
"\xE3\x81" GB18030
"\xE3\x81" ASCII-8BIT
"\xE3\x81" ASCII-8BIT
"\uFFFDx" UTF-8
"<3>x" UTF-8
"???x" US-ASCII
"<1><1><1>x" US-ASCII
"???x" EUC-JP
"<1><1><1>x" EUC-JP
"\xF0\x9F\x98x" Shift_JIS
"\xF0\x9F\x98x" Shift_JIS
"\xF0\x9F\x98x".dup.force_encoding("UTF-16BE") UTF-16BE
"\xF0\x9F\x98x".dup.force_encoding("UTF-16BE") UTF-16BE
"\xF0\x9F\x98x".dup.force_encoding("UTF-16LE") UTF-16LE
"\xF0\x9F\x98x".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFD\xFF\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"<\x00\x00\x004\x00\x00\x00>\x00\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"\xF0\x9F\x98x" GB18030
"\xF0\x9F\x98x" GB18030
"\xF0\x9F\x98x" ASCII-8BIT
"\xF0\x9F\x98x" ASCII-8BIT
"ok" UTF-8
"ok" UTF-8
"ok" US-ASCII
"ok" US-ASCII
"ok" EUC-JP
"ok" EUC-JP
"ok" Shift_JIS
"ok" Shift_JIS
"ok".dup.force_encoding("UTF-16BE") UTF-16BE
"ok".dup.force_encoding("UTF-16BE") UTF-16BE
"ok".dup.force_encoding("UTF-16LE") UTF-16LE
"ok".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFD\xFF\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"<\x00\x00\x002\x00\x00\x00>\x00\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"ok" GB18030
"ok" GB18030
"ok" ASCII-8BIT
"ok" ASCII-8BIT
"\uFFFD\uFFFD\u3042" UTF-8
"<2><1>\u3042" UTF-8
"??????" US-ASCII
"<1><1><1><1><1><1>" US-ASCII
"??????" EUC-JP
"<1><1><1><1><1><1>" EUC-JP
"\xE3\x81?\xE3\x81?" Shift_JIS
"\xE3\x81<1>\xE3\x81<1>" Shift_JIS
"\xE3\x81\xFF\xE3\x81\x82".dup.force_encoding("UTF-16BE") UTF-16BE
"\xE3\x81\xFF\xE3\x81\x82".dup.force_encoding("UTF-16BE") UTF-16BE
"\xE3\x81\xFF\xE3\x81\x82".dup.force_encoding("UTF-16LE") UTF-16LE
"\xE3\x81\xFF\xE3\x81\x82".dup.force_encoding("UTF-16LE") UTF-16LE
"\xFD\xFF\x00\x00\xFD\xFF\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"<\x00\x00\x004\x00\x00\x00>\x00\x00\x00<\x00\x00\x002\x00\x00\x00>\x00\x00\x00".dup.force_encoding("UTF-32LE") UTF-32LE
"\xE3\x81?\xE3\x81?" GB18030
"\xE3\x81<1>\xE3\x81<1>" GB18030
"\xE3\x81\xFF\xE3\x81\x82" ASCII-8BIT
"\xE3\x81\xFF\xE3\x81\x82" ASCII-8BIT
"a" UTF-8
"a\u00E9" UTF-8
ArgumentError: replacement must be valid byte sequence '"\xFE"'
Encoding::CompatibilityError: incompatible character encodings: UTF-8 and EUC-JP
TypeError: no implicit conversion of Integer into String
