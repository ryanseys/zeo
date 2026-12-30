# The character selectors that count, delete, squeeze, tr and, since 4.1, the
# strips read: ranges, `^`, escapes, and several of them at once.
def show
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

s = "héllo wörld-^\\ aabb"
["l", "a-z", "^a-z", "é-ö", "\\^", "a\\-z", "-a", "a-", "^", "\\\\", ""].each do |set|
  show { [set, s.count(set), s.delete(set), s.squeeze(set)] }
end
show { s.count("a-z", "^l") }
show { s.delete("a-z", "^l", "l-o") }
show { s.count("z-a") }
show { s.count }
show { "aa  bb".squeeze }
show { "xxhixx".strip("x") }
show { "xxhixx".lstrip("a-x", "^h") }
show { "xxhixx".rstrip("^h") }
show { "hello".tr("el", "ip") }
show { "hello".tr("a-y", "b-z") }
show { "hello".tr("^l", "*") }
show { "hello".tr("elo", "1") }
show { "hello".tr("l", "") }
show { "héllö".tr("é-ö", "a-z") }
show { "aabbcc".tr_s("ab", "x") }
show { "aabbcc".tr_s("ab", "xy") }
show { "日本語".tr("日-語", "x") }
show { "日本語".encode("EUC-JP").tr("日".encode("EUC-JP"), "x").encode("UTF-8") }
show { "a\xffb".count("a") }
show { "a\xffb".delete("b") }
show { "é".count("é".encode("ISO-8859-1")) }

# A Hash can stand for both of tr's arguments since 4.1.
p "".method(:tr).arity, "".method(:tr_s).arity

__END__
["l", 3, "héo wörd-^\\ aabb", "hélo wörld-^\\ aabb"]
["a-z", 12, "é ö-^\\ ", "hélo wörld-^\\ ab"]
["^a-z", 7, "hllowrldaabb", "héllo wörld-^\\ aabb"]
["é-ö", 2, "hllo wrld-^\\ aabb", "héllo wörld-^\\ aabb"]
["\\^", 1, "héllo wörld-\\ aabb", "héllo wörld-^\\ aabb"]
["a\\-z", 3, "héllo wörld^\\ bb", "héllo wörld-^\\ abb"]
["-a", 3, "héllo wörld^\\ bb", "héllo wörld-^\\ abb"]
["a-", 3, "héllo wörld^\\ bb", "héllo wörld-^\\ abb"]
["^", 1, "héllo wörld-\\ aabb", "héllo wörld-^\\ aabb"]
["\\\\", 1, "héllo wörld-^ aabb", "héllo wörld-^\\ aabb"]
["", 0, "héllo wörld-^\\ aabb", "héllo wörld-^\\ aabb"]
9
"héll wörld-^\\ aabb"
ArgumentError: invalid range "z-a" in string transliteration
ArgumentError: wrong number of arguments (given 0, expected 1+)
"a b"
"hi"
"hixx"
"xxh"
"hippo"
"ifmmp"
"**ll*"
"h1111"
"heo"
"halln"
"xcc"
"xycc"
"xxx"
"x本語"
ArgumentError: invalid byte sequence in UTF-8
ArgumentError: invalid byte sequence in UTF-8
Encoding::CompatibilityError: incompatible character encodings: UTF-8 and ISO-8859-1
-1
2
