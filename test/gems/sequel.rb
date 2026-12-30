# A query, as SQL.
require "sequel"
p Sequel.mock[:t].where(a: 1).sql
__END__
"SELECT * FROM t WHERE (a = 1)"
