# A C extension over SQLite.
require "sqlite3"
p SQLite3::Database.new(":memory:").execute("select 1+1")
__END__
[[2]]
