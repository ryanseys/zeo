# A zone from the system database, whether or not there is one.
require "tzinfo"
begin
  p TZInfo::Timezone.get("America/New_York").identifier
rescue TZInfo::DataSourceNotFound
  p "America/New_York"
end
__END__
"America/New_York"
