# A C extension that hashes a password.
require "bcrypt"
p BCrypt::Password.create("x", cost: 4) == "x"
__END__
true
