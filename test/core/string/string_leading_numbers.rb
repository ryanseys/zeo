# The number a string starts with, and what stops it.
%w[0x_a 0b1010 0d10 0o7 -0x1f 08 0b12 _1 1__2 1_ +1 - 0_8 0x z 9zz 123456789012345678901234567890].each do |s|
  p [s, s.to_i, s.to_i(0), s.to_i(2), s.to_i(8), s.to_i(16), s.to_i(36), s.hex, s.oct]
end
%w[1.5 .5 -.5 1. 9.e1 1.e 1_0.5_0 1__0 1_.5 1e5 1e 1e+ 1E-2 1e1_0 -0 . e1 0x1f -0x1f -0x1.8p1 -0xg -0x1p 1..5].each do |s|
  p [s, s.to_f]
end
p " \v\t12".to_i, "\u00a012".to_i, "1\0002".to_i
%i[to_i to_f to_r to_c hex oct undump].each do |m|
  "1".encode("UTF-16LE").send(m)
rescue => e
  puts "#{m} #{e.class}: #{e.message}"
end
p "é#\{x}".encode("UTF-16LE").dump, "é".encode("UTF-16LE").dump.undump
__END__
["0x_a", 0, 0, 0, 0, 0, 1198, 0, 0]
["0b1010", 0, 10, 10, 0, 725008, 18522468, 725008, 10]
["0d10", 10, 10, 0, 0, 3344, 16884, 3344, 10]
["0o7", 0, 7, 0, 7, 0, 871, 0, 7]
["-0x1f", 0, -31, 0, 0, -31, -42819, -31, -31]
["08", 8, 0, 0, 0, 8, 8, 8, 0]
["0b12", 0, 1, 1, 0, 2834, 14294, 2834, 1]
["_1", 0, 0, 0, 0, 0, 0, 0, 0]
["1__2", 1, 1, 1, 1, 1, 1, 1, 1]
["1_", 1, 1, 1, 1, 1, 1, 1, 1]
["+1", 1, 1, 1, 1, 1, 1, 1, 1]
["-", 0, 0, 0, 0, 0, 0, 0, 0]
["0_8", 8, 0, 0, 0, 8, 8, 8, 0]
["0x", 0, 0, 0, 0, 0, 33, 0, 0]
["z", 0, 0, 0, 0, 0, 35, 0, 0]
["9zz", 9, 9, 0, 0, 9, 12959, 9, 0]
["123456789012345678901234567890", 123456789012345678901234567890, 123456789012345678901234567890, 1, 342391, 94522879687365475552814062743484560, 1436287679432363134028105837355561937436483460, 94522879687365475552814062743484560, 342391]
["1.5", 1.5]
[".5", 0.5]
["-.5", -0.5]
["1.", 1.0]
["9.e1", 90.0]
["1.e", 1.0]
["1_0.5_0", 10.5]
["1__0", 1.0]
["1_.5", 1.0]
["1e5", 100000.0]
["1e", 1.0]
["1e+", 1.0]
["1E-2", 0.01]
["1e1_0", 10000000000.0]
["-0", -0.0]
[".", 0.0]
["e1", 0.0]
["0x1f", 0.0]
["-0x1f", -31.0]
["-0x1.8p1", -3.0]
["-0xg", 0.0]
["-0x1p", 0.0]
["1..5", 1.0]
12
0
1
to_i Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
to_f Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
to_r Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
to_c Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
hex Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
oct Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
undump Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
"\"\\xE9\\x00#\\x00{\\x00x\\x00}\\x00\".dup.force_encoding(\"UTF-16LE\")"
"\u00E9"
