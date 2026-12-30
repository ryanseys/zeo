# Every method that takes a string may be given its own receiver.
def show(name)
  print name, " "
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

s = "ab"
%i[+ == <=> === =~ eql? equal? casecmp casecmp? include? start_with? end_with? index rindex
   byteindex byterindex count delete squeeze strip lstrip rstrip delete_prefix delete_suffix
   partition rpartition split each_line lines chomp unpack scan match match?
   center ljust rjust tr tr_s upto insert encode force_encoding sum % *].each do |m|
  show(m) { x = s.dup; r = x.__send__(m, x); r.is_a?(Enumerator) ? r.to_a : r }
end
show(:tr) { x = s.dup; x.tr(x, x) }
show(:center) { x = s.dup; x.center(7, x) }
show(:insert) { x = s.dup; x.insert(1, x) }
show(:[]=) { x = s.dup; x[x] = x; x }
show(:[]) { x = s.dup; x[x] }
show(:slice!) { x = s.dup; [x.slice!(x), x] }
%i[<< concat prepend replace].each { |m| show(m) { x = s.dup; x.__send__(m, x); x } }
show(:concat) { x = s.dup; x.concat(x, x) }
show(:prepend) { x = s.dup; x.prepend(x, x) }
%i[delete! squeeze! chomp! delete_prefix! delete_suffix!].each do |m|
  show(m) { x = s.dup; [x.__send__(m, x), x] }
end
__END__
+ "abab"
== true
<=> 0
=== true
=~ TypeError: type mismatch: String given
eql? true
equal? true
casecmp 0
casecmp? true
include? true
start_with? true
end_with? true
index 0
rindex 0
byteindex 0
byterindex 0
count 2
delete ""
squeeze "ab"
strip ""
lstrip ""
rstrip ""
delete_prefix ""
delete_suffix ""
partition ["", "ab", ""]
rpartition ["", "ab", ""]
split []
each_line ["ab"]
lines ["ab"]
chomp ""
unpack ["a", "0"]
scan ["ab"]
match #<MatchData "ab">
match? true
center TypeError: no implicit conversion of String into Integer
ljust TypeError: no implicit conversion of String into Integer
rjust TypeError: no implicit conversion of String into Integer
tr TypeError: wrong argument type String (expected Hash)
tr_s ArgumentError: wrong number of arguments (given 1, expected 2)
upto ["ab"]
insert ArgumentError: wrong number of arguments (given 1, expected 2)
encode Encoding::ConverterNotFoundError: code converter not found (UTF-8 to ab)
force_encoding ArgumentError: unknown encoding name - ab
sum TypeError: no implicit conversion of String into Integer
% "ab"
* TypeError: no implicit conversion of String into Integer
tr "ab"
center "abababa"
insert "aabb"
[]= "ab"
[] "ab"
slice! ["ab", ""]
<< "abab"
concat "abab"
prepend "abab"
replace "ab"
concat "ababab"
prepend "ababab"
delete! ["", ""]
squeeze! [nil, "ab"]
chomp! ["", ""]
delete_prefix! ["", ""]
delete_suffix! ["", ""]
