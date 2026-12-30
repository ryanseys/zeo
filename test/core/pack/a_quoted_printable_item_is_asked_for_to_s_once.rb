# `pack("M")` asks `to_s` once, and falls back when it gives no String.

o = Object.new
def o.to_s = (puts "to_s"; 5)
puts [o].pack("M").sub(/0x\h+/, "")
__END__
to_s
#<Object:>=
