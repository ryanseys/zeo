# A failed socket(2) raises the class its errno names, whichever errno it is.
# An unmapped one used to surface as a bare SystemCallError.
#
# Which errno a refused protocol gets is the kernel's choice (EPROTONOSUPPORT
# on Linux, EPROTOTYPE on macOS), so this holds the class to the errno it
# carries rather than to a name.
require "socket"

begin
  Socket.new(:INET, :STREAM, 255)
rescue SystemCallError => e
  p e.class == SystemCallError
  p e.class.name.start_with?("Errno::")
  p e.class::Errno == e.errno
end
__END__
false
true
true
