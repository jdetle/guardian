-- One projection for page reports, drill-downs, suggestions and funnels.
-- Retain the exact original signals for diagnostics. Match the old relay by
-- tenant, service and name so unrelated navigation events are unaffected.
WITH classified AS NOT MATERIALIZED (
 SELECT *,
   CASE WHEN tenant_id='agentdds' AND kind='event' AND envelope->>'name'='navigation.viewed'
     AND envelope#>>'{resource,service_name}'='agentdds-web'
     THEN CASE envelope#>>'{attributes,page}'
       WHEN 'home' THEN '/' WHEN 'pricing' THEN '/pricing' WHEN 'privacy' THEN '/privacy'
       WHEN 'auth' THEN '/auth/*' WHEN 'recruiting' THEN '/account/recruiting' ELSE '/(other)' END
   END AS old_path,
   CASE WHEN source='posthog' AND nullif(envelope#>>'{identity,session_id}','') IS NULL
     AND jsonb_typeof(envelope#>'{body,$session_id}')='string'
     THEN nullif(btrim(envelope#>>'{body,$session_id}'),'') END AS original_session,
   CASE WHEN kind IN ('page','event') THEN
     coalesce(envelope->>'name','') LIKE 'synthetic.%'
     OR coalesce(envelope#>>'{attributes,traffic_type}','') IN ('test','synthetic')
     OR (kind='page' AND '/__ci-smoke-test' IN (coalesce(envelope->>'name',''),coalesce(envelope#>>'{context,pathname}','')))
     -- One-time release checks before explicit traffic tagging. These are
     -- individual signal IDs, never visitor IDs, routes or time ranges.
     OR (tenant_id,signal_id) IN (
       ('agentdds','01MAHNPFK8JBBTNCTT1KHK87T4'),
       ('agentdds','01MAHNPFK2E7RCG3TJNX72NHCJ'),
       ('agentdds','01MAHNPFJWS8HJXXSXY9MBQY28'),
       ('agentdds','01MAHNPBPJHZVVSTDP3MB73FCP'),
       ('agentdds','01MAHNPBM2D0043P7T5KQ7BZM6'),
       ('agentdds','01MAHNP7YYWVG9ZZ922WX82HP3'),
       ('agentdds','01MAHNP7YPV0JXZGZDSNHZN95Y'),
       ('agentdds','01MAHNP7X8C7ZEZ1FG6EVP6A9W'),
       ('agentdds','01MAHNP7S698BTDNV7N93QSM97'),
       ('agentdds','01MAHNP7RYFNAN6EFC4HPJGNVZ'),
       ('agentdds','01MAHNP7MSTW8ZPSQWAPF08FHG'),
       ('agentdds','01MAHNP2RMNMRPB7BGT4RPKKZJ'),
       ('agentdds','01MAHNP2PDBBRRQ2Q6282MT5NZ'),
       ('agentdds','01MAHNP2NRKYKQAQ3A9JYHJRNQ'),
       ('automate-ethically','01MAHZ24H3ZX3SZH6PYE1Z6FF7'),
       ('automate-ethically','01MAHZ249MQ7MK05RBAN0VPD2W'),
       ('automate-ethically','01MAHZ243CT9TBQSW9Z349ZX1N'),
       ('automate-ethically','01MAHZ23QXY7YJ078KT238NG5V'),
       ('lovelace','01MAHZ19Z9EJ3WTMB4WABH9SGD'),
       ('lovelace','01MAHZ19RZ3X1NM7D7J3WM5KPD'),
       ('lovelace','01MAHZ19RTM92WGBBNGAR5AVH9'),
       ('lovelace','01MAHZ19QMNAH9QX9V254AYQ8N'),
       ('lovelace','01MAHZ19QGXXN2T0WHY0EPBW2Z'),
       ('lovelace','01MAHZ19N77YESEY3NN38P5XR7'),
       ('lovelace','01MAHZ19HD5RGP9G7THGG6DC0W'),
       ('lovelace','01MAHZ197QMC8KNF35KXYYHHEN'),
       ('lovelace','01MAHZ197KHVPX68XETARGA5S1'),
       ('lovelace','01MAHZ197ECEXZJHC0VZESY7CP'),
       ('lovelace','01MAHZ1976MEH7CJ6ZGCCKKYRM'),
       ('lovelace','01MAHZ18NZZJ4KY0XVYHGCCE4B'),
       ('lovelace','01MAHZ18NHK650RP5CJ0NK2ATH'),
       ('lovelace','01MAHZ18NA7J1YNPE76WGP10JN'),
       ('lovelace','01MAHZ18J6D4SFEX184RB1RJC2'),
       ('lovelace','01MAHZ18J14MTM9S2GFGSM8A8B'),
       ('lovelace','01MAHZ186HZJSNCA8A0QVT02EG'),
       ('lovelace','01MAHZ17X2JTMRH7MDBJ2HS863'),
       ('lovelace','01MAHZ17WY1NDTTVY6XWRW38F1'),
       ('lovelace','01MAHZ17WP49Y3CKAZ08ETEK68'),
       ('lovelace','01MAHZ0GXY4P84RBSJGAF6Z6T8'),
       ('lovelace','01MAHZ0GXXYBZ1S3WDN21BD0ZP')
     )
     ELSE false END AS is_test
 FROM raw_envelopes
), traffic AS NOT MATERIALIZED (
 SELECT tenant_id,ingested_at,signal_id,source,source_event_id,received_via,old_path,is_test,
   CASE WHEN old_path IS NOT NULL THEN 'page' ELSE kind END AS kind,
   CASE WHEN old_path IS NOT NULL THEN envelope || jsonb_build_object(
      'kind','page','name','$pageview','context',jsonb_build_object('pathname',old_path))
     WHEN original_session IS NOT NULL THEN envelope || jsonb_build_object('identity',
        (CASE WHEN jsonb_typeof(envelope->'identity')='object' THEN envelope->'identity' ELSE '{}'::jsonb END)
        || jsonb_build_object('session_id',original_session))
     ELSE envelope END AS envelope
 FROM classified
), audience AS NOT MATERIALIZED (SELECT * FROM traffic WHERE NOT is_test),
-- Path and visitor queries need neither rewritten session IDs nor a copy
-- of each JSON payload. Keep kind indexable on both sides of the union.
journey_signals AS NOT MATERIALIZED (
 SELECT tenant_id,ingested_at,signal_id,source,received_via,kind,envelope
 FROM classified WHERE NOT is_test AND old_path IS NULL
 UNION ALL
 SELECT tenant_id,ingested_at,signal_id,source,received_via,kind,envelope
 FROM traffic WHERE tenant_id='agentdds' AND NOT is_test AND old_path IS NOT NULL
)
