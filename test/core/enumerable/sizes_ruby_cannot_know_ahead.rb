# An enumerator without a block has a size only where Ruby can count without
# walking: not for `String#upto`, a Range of Strings, or anything a stream reads.

p "a".upto("c").size, "a".upto("c", true).size, 1.upto(4).size
p ("a".."e").each.size, ("a".."e").step(2).size, ("a".."e").each_slice(2).size
p "abc".each_char.size, "a\u00e9".each_byte.size, "ab\nc".each_line.size
p "e\u0301a".each_grapheme_cluster.size, "abc".gsub(/b/).size

File.open(__FILE__) do |file|
  p file.each.size, file.each_line.size, file.each_char.size, file.each_byte.size
end
__END__
nil
nil
4
nil
nil
nil
3
3
nil
2
nil
nil
nil
nil
nil
