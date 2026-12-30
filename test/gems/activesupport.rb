# The core extensions.
require "active_support/all"
p "user_name".camelize, 3.days.to_i, [1, 2, 3].in_groups_of(2)
p({ a: 1 }.with_indifferent_access["a"])
__END__
"UserName"
259200
[[1, 2], [3, nil]]
1
