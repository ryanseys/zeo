# `pack("M")` calls `to_s` once. An answer that is not a String is replaced by
# the object's plain name.

object = Object.new
def object.to_s
  $calls = $calls.to_i + 1
  5
end
p [object].pack("M").sub(/0x\h+/, "0x"), $calls

class Text < String; end
other = Object.new
def other.to_s = Text.new("sub=class")
p [other].pack("M")
__END__
"#<Object:0x>=\n"
1
"sub=3Dclass=\n"
