# The template's encoding is the start, an argument with characters of its own
# moves it, and two that disagree raise. Widths count characters.

latin = "\u00e9".encode("ISO-8859-1")

def show(s) = p([s, s.encoding])

show format("%s", "abc".b)
show format("%s".b, "\u00e9")
show format("a%s", latin)
show format("%s".encode("US-ASCII"), "\u00e9")
show format("%c".encode("US-ASCII"), 200)
show format("%c%c", 0x3042, "\u00e9tude")
show format("%4s|%-4s|%.2s|%4c|%-3c|", "\u00e9", "\u00e9", "\u00e9\u00e8\u00ea", "\u00e9", 233)
show format("%.1s", "\xff\xfe")

begin
  format("\u00e9%s", latin)
rescue Encoding::CompatibilityError => e
  puts e.message
end
begin
  format("%s".encode("UTF-16LE"), 1)
rescue Encoding::CompatibilityError => e
  puts e.message
end
__END__
["abc", #<Encoding:UTF-8>]
["é", #<Encoding:UTF-8>]
["a\xE9", #<Encoding:ISO-8859-1>]
["é", #<Encoding:UTF-8>]
["\xC8", #<Encoding:BINARY (ASCII-8BIT)>]
["あé", #<Encoding:UTF-8>]
["   é|é   |éè|   é|é  |", #<Encoding:UTF-8>]
["\xFF", #<Encoding:UTF-8>]
incompatible character encodings: UTF-8 and ISO-8859-1
ASCII incompatible encoding: UTF-16LE
